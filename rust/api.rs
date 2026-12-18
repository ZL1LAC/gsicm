use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path as AxumPath, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Router, http};
use regex::Regex;
use serde::Deserialize;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::acquisition::{acquire_http, target_time};
use crate::models::{
    AuthState, FileEntry, FileFolder, FilesState, Job, JobStatus, JobSummary, JobSummaryFields,
    ManagerState, OutputSummary, OutputSummaryFields, Profile, ProfileWithBlockers, Projection,
    Settings, Source,
};
use crate::store::{Store, StoreError};
use chrono::{DateTime, Utc};

#[derive(Clone)]
pub struct AppState {
    store: Arc<Store>,
    root: Arc<PathBuf>,
    password: Option<Arc<str>>,
    session_token: Arc<str>,
    public_access: bool,
}

impl AppState {
    pub fn new(store: Store, root: PathBuf) -> Self {
        let password = std::env::var("GSICM_PASSWORD")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(Arc::<str>::from);
        Self {
            store: Arc::new(store),
            root: Arc::new(root),
            password,
            session_token: Arc::from(Uuid::new_v4().simple().to_string()),
            public_access: std::env::var("GSICM_PUBLIC").as_deref() == Ok("1"),
        }
    }
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

pub fn router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/state", get(read_state))
        .route("/settings", put(write_settings))
        .route("/sources/{id}", put(write_source).delete(delete_source))
        .route("/sources/{id}/test", post(test_source))
        .route("/profiles/{id}", put(write_profile).delete(delete_profile))
        .route("/profiles/{id}/run", post(run_profile))
        .route("/jobs/{id}", get(read_job))
        .route("/jobs/{id}/cancel", post(cancel_job))
        .route("/images/{id}", get(read_image))
        .route("/files", get(read_files))
        .route("/files/{folder}/{name}", axum::routing::delete(delete_file))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            authorize_request,
        ));

    Router::new().nest(
        "/api",
        Router::new()
            .route("/auth", get(auth_state))
            .route("/login", post(login))
            .route("/logout", post(logout))
            .merge(protected)
            .fallback(unknown_endpoint)
            .with_state(state)
            .layer(middleware::from_fn(api_headers)),
    )
}

async fn api_headers(request: Request, next: Next) -> Response {
    let is_safe = matches!(*request.method(), Method::GET | Method::HEAD);
    let response = if !is_safe
        && !request
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("application/json"))
    {
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(serde_json::json!({ "error": "JSON requests required." })),
        )
            .into_response()
    } else {
        next.run(request).await
    };
    let mut response = response;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
}

async fn authorize_request(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if !state.public_access {
        if let (Some(origin), Some(host)) = (
            request.headers().get(ORIGIN).and_then(|v| v.to_str().ok()),
            request.headers().get(HOST).and_then(|v| v.to_str().ok()),
        ) {
            if origin != format!("http://{host}") {
                return (
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({ "error": "Untrusted origin." })),
                )
                    .into_response();
            }
        }
    }
    if state.password.is_some() && !authorized(&state, request.headers()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Password login required." })),
        )
            .into_response();
    }
    next.run(request).await
}

fn authorized(state: &AppState, headers: &http::HeaderMap) -> bool {
    let token = headers
        .get(COOKIE)
        .and_then(|value| value.to_str().ok())
        .into_iter()
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find_map(|(name, value)| (name == "gsicm_session").then_some(value));
    let Some(token) = token else {
        return false;
    };
    token.len() == state.session_token.len()
        && bool::from(token.as_bytes().ct_eq(state.session_token.as_bytes()))
}

async fn auth_state(State(state): State<AppState>, headers: http::HeaderMap) -> Json<AuthState> {
    Json(AuthState {
        required: state.password.is_some(),
        authenticated: state.password.is_none() || authorized(&state, &headers),
    })
}

async fn login(
    State(state): State<AppState>,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = body.map_err(|error| ApiError::bad_request(error.body_text()))?;
    let Some(password) = &state.password else {
        return Ok(Json(serde_json::json!({ "ok": true })).into_response());
    };
    let expected = password.as_bytes();
    let attempt = body.password.as_bytes();
    let matches = expected.len() == attempt.len() && bool::from(expected.ct_eq(attempt));
    if !matches {
        return Err(ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "Incorrect password.".into(),
        });
    }
    let mut response = Json(serde_json::json!({ "ok": true })).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&format!(
            "gsicm_session={}; HttpOnly; SameSite=Strict; Path=/",
            state.session_token
        ))
        .map_err(|error| ApiError::bad_request(error.to_string()))?,
    );
    Ok(response)
}

async fn logout() -> Response {
    let mut response = Json(serde_json::json!({ "ok": true })).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_static("gsicm_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
    );
    response
}

async fn unknown_endpoint() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({ "error": "Unknown endpoint." })),
    )
        .into_response()
}

async fn read_state(State(state): State<AppState>) -> Result<Json<ManagerState>, ApiError> {
    let sources = state.store.sources()?;
    let all_profiles = state.store.profiles()?;
    let hide_default_profiles = all_profiles
        .iter()
        .any(|profile| profile.id == "pacific-raw");
    let profiles = all_profiles
        .into_iter()
        .filter(|profile| !hide_default_profiles || !matches!(profile.id.as_str(), "map" | "globe"))
        .map(|profile| ProfileWithBlockers {
            blockers: blockers(&profile, &sources),
            profile,
        })
        .collect();
    let mut jobs = state
        .store
        .list::<Job>("jobs")?
        .into_iter()
        .map(job_summary)
        .collect::<Vec<_>>();
    jobs.sort_by(|left, right| right.job.started_at.cmp(&left.job.started_at));
    let outputs = state
        .store
        .outputs()?
        .into_iter()
        .map(output_summary)
        .collect();
    let active = state
        .store
        .list::<Job>("jobs")?
        .into_iter()
        .any(|job| matches!(job.status, JobStatus::Queued | JobStatus::Running));
    Ok(Json(ManagerState {
        sources,
        profiles,
        settings: state.store.settings()?,
        jobs,
        outputs,
        underlays: underlays(state.root.as_path())?,
        active_job: None,
        locked: active,
        testing_source_ids: Vec::new(),
        can_run_jobs: true,
    }))
}

async fn write_settings(
    State(state): State<AppState>,
    settings: Result<Json<Settings>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let Json(settings) = settings.map_err(|error| ApiError::bad_request(error.body_text()))?;
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Wait for the active operation to finish.".into(),
        });
    }
    validate_settings(&settings)?;
    state.store.put("settings", "main", &settings)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn write_source(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    source: Result<Json<Source>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Wait for active jobs and source tests before editing configuration.".into(),
        });
    }
    let Json(mut source) = source.map_err(|error| ApiError::bad_request(error.body_text()))?;
    source.id = id;
    validate_source(&source)?;
    if source.enabled
        && source.location.is_empty()
        && source.transport != crate::models::Transport::S3
    {
        return Err(ApiError::bad_request("Enter a source URL."));
    }

    let prior = state.store.get::<Source>("sources", &source.id)?;
    let unchanged = prior
        .as_ref()
        .is_some_and(|previous| same_source_configuration(previous, &source));
    source.validation = if unchanged {
        prior.and_then(|previous| previous.validation)
    } else {
        None
    };
    if !unchanged {
        for image in state.store.images()? {
            if image.source_id == source.id {
                state.store.delete("images", &image.id)?;
            }
        }
    }
    state.store.put("sources", &source.id, &source)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn delete_source(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Processing is active.".into(),
        });
    }
    if state.store.profiles()?.iter().any(|profile| {
        profile.source_ids.contains(&id) || profile.optional_source_ids.contains(&id)
    }) {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Remove this source from profiles first.".into(),
        });
    }
    state.store.delete("sources", &id)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn write_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    profile: Result<Json<Profile>, JsonRejection>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Processing is active.".into(),
        });
    }
    let Json(mut profile) = profile.map_err(|error| ApiError::bad_request(error.body_text()))?;
    profile.id = id;
    validate_profile(&profile)?;
    if !underlays(state.root.as_path())?.contains(&profile.underlay) {
        return Err(ApiError::bad_request("Choose a bundled underlay."));
    }
    if profile.projection == Projection::Disk
        && (profile.source_ids.len() != 1 || !profile.optional_source_ids.is_empty())
    {
        return Err(ApiError::bad_request(
            "Select exactly one satellite for a false-color disk.",
        ));
    }
    let all_source_ids = profile
        .source_ids
        .iter()
        .chain(&profile.optional_source_ids)
        .collect::<Vec<_>>();
    if all_source_ids
        .iter()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != all_source_ids.len()
    {
        return Err(ApiError::bad_request("Duplicate required sources."));
    }
    let sources = state.store.sources()?;
    let satellite_names = all_source_ids
        .iter()
        .map(|id| {
            sources
                .iter()
                .find(|source| source.id.as_str() == id.as_str())
        })
        .collect::<Vec<_>>();
    if satellite_names.iter().any(Option::is_none)
        || satellite_names
            .iter()
            .filter_map(|source| source.map(|source| &source.satellite))
            .collect::<std::collections::HashSet<_>>()
            .len()
            != satellite_names.len()
    {
        return Err(ApiError::bad_request(
            "Choose existing sources with distinct satellite identities.",
        ));
    }
    state.store.put("profiles", &profile.id, &profile)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn delete_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let jobs = state.store.list::<Job>("jobs")?;
    if jobs.iter().any(|job| {
        job.profile_id == id && matches!(job.status, JobStatus::Running | JobStatus::Queued)
    }) {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "This profile has an active job. Wait for it to finish or cancel it in Jobs before deleting the profile.".into(),
        });
    }
    if state.store.get::<Profile>("profiles", &id)?.is_none() {
        return Err(ApiError {
            status: StatusCode::NOT_FOUND,
            message: "Profile not found.".into(),
        });
    }
    state.store.delete("profiles", &id)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RunRequest {
    target_time: Option<String>,
    day: Option<String>,
}

async fn test_source(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(body) = body.map_err(|error| ApiError::bad_request(error.body_text()))?;
    let source = state
        .store
        .get::<Source>("sources", &id)?
        .ok_or_else(|| ApiError {
            status: StatusCode::NOT_FOUND,
            message: "Source not found.".into(),
        })?;
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Wait for the active operation to finish.".into(),
        });
    }
    let target = if let Some(value) = body.get("targetTime").and_then(|value| value.as_str()) {
        DateTime::parse_from_rfc3339(value)
            .map(|value| value.with_timezone(&Utc))
            .map_err(|_| ApiError::bad_request("targetTime must be a valid UTC timestamp."))?
    } else {
        target_time(Utc::now(), state.store.settings()?.poll_minutes)
    };
    match acquire_http(&state.store, &source, target, 30).await {
        Ok(image) => {
            let validation = crate::models::SourceValidation {
                at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                compatible: source.clean_confirmed,
                message: if source.clean_confirmed {
                    format!(
                        "Image validated at {}. Dimensions and observation timestamp match. Clean imagery confirmed by operator.",
                        image.observation_time
                    )
                } else {
                    "Image decoded. Inspect preview, verify full-disc geometry and absence of labels/coastlines, then confirm and retest.".into()
                },
                image_id: Some(image.id.clone()),
            };
            state.store.put(
                "sources",
                &source.id.clone(),
                &Source {
                    validation: Some(validation.clone()),
                    ..source.clone()
                },
            )?;
            Ok((
                StatusCode::OK,
                Json(serde_json::json!({
                    "at": validation.at,
                    "compatible": validation.compatible,
                    "message": validation.message,
                    "imageId": validation.image_id,
                    "image": {
                        "id": image.id,
                        "sourceId": image.source_id,
                        "observationTime": image.observation_time,
                        "acquiredAt": image.acquired_at,
                        "width": image.width,
                        "height": image.height,
                        "hash": image.hash,
                        "remoteKey": image.remote_key,
                        "nominalTime": image.nominal_time,
                        "geometry": image.geometry
                    }
                })),
            )
                .into_response())
        }
        Err(error) => {
            let validation = crate::models::SourceValidation {
                at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                compatible: false,
                message: error.to_string(),
                image_id: None,
            };
            state.store.put(
                "sources",
                &source.id.clone(),
                &Source {
                    validation: Some(validation.clone()),
                    ..source.clone()
                },
            )?;
            Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(serde_json::json!({
                    "at": validation.at,
                    "compatible": validation.compatible,
                    "message": validation.message
                })),
            )
                .into_response())
        }
    }
}

async fn run_profile(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    request: Result<Json<RunRequest>, JsonRejection>,
) -> Result<Json<Vec<Job>>, ApiError> {
    let Json(request) = request.map_err(|error| ApiError::bad_request(error.body_text()))?;
    if request.day.is_some() && request.target_time.is_some() {
        return Err(ApiError::bad_request(
            "Provide a day or targetTime, not both.",
        ));
    }
    if let Some(day) = request.day {
        if !Regex::new(r"^\d{4}-\d{2}-\d{2}$")
            .expect("static regex")
            .is_match(&day)
        {
            return Err(ApiError::bad_request(
                "day must be a valid UTC date (YYYY-MM-DD).",
            ));
        }
        let start = chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map_err(|_| ApiError::bad_request("day must be a valid UTC date (YYYY-MM-DD)."))?
            .and_hms_opt(0, 0, 0)
            .expect("valid date")
            .and_utc();
        return enqueue_targets(
            &state,
            &id,
            (0..24)
                .map(|hour| start + chrono::Duration::hours(hour))
                .collect(),
            true,
        )
        .map(Json);
    }
    let target = if let Some(value) = request.target_time {
        DateTime::parse_from_rfc3339(&value)
            .map(|value| value.with_timezone(&Utc))
            .map_err(|_| ApiError::bad_request("targetTime must be a valid UTC timestamp."))?
    } else {
        target_time(Utc::now(), state.store.settings()?.poll_minutes)
    };
    enqueue_targets(&state, &id, vec![target], false).map(Json)
}

fn enqueue_targets(
    state: &AppState,
    profile_id: &str,
    targets: Vec<DateTime<Utc>>,
    full_day: bool,
) -> Result<Vec<Job>, ApiError> {
    let profile = state
        .store
        .get::<Profile>("profiles", profile_id)?
        .ok_or_else(|| ApiError::bad_request("Profile not found."))?;
    let sources = state.store.sources()?;
    let reasons = blockers(&profile, &sources);
    if !reasons.is_empty() {
        return Err(ApiError::bad_request(reasons.join("; ")));
    }
    let existing = state.store.list::<Job>("jobs")?.into_iter().find(|job| {
        job.profile_id == profile_id && matches!(job.status, JobStatus::Queued | JobStatus::Running)
    });
    if let Some(existing) = existing {
        if full_day {
            return Err(ApiError::bad_request(
                "Wait for this profile's queued stitches to finish before starting a full day.",
            ));
        }
        return Ok(vec![existing]);
    }
    let batch_id = full_day.then(|| Uuid::new_v4().simple().to_string());
    let jobs = targets
        .into_iter()
        .map(|target| Job {
            batch_id: batch_id.clone(),
            batch_day: batch_id
                .as_ref()
                .map(|_| target.format("%Y-%m-%d").to_string()),
            id: Uuid::new_v4().simple().to_string(),
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            target_time: target.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            started_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            finished_at: None,
            status: JobStatus::Queued,
            message: "Waiting for compositor".into(),
            logs: String::new(),
            stage: None,
            stage_started_at: None,
            last_activity_at: None,
            sources: None,
        })
        .collect::<Vec<_>>();
    for job in &jobs {
        state.store.put("jobs", &job.id, job)?;
    }
    Ok(jobs)
}

async fn read_job(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Job>, ApiError> {
    state
        .store
        .get::<Job>("jobs", &id)?
        .map(Json)
        .ok_or_else(|| ApiError {
            status: StatusCode::NOT_FOUND,
            message: "Not found.".into(),
        })
}

async fn cancel_job(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if let Some(mut job) = state.store.get::<Job>("jobs", &id)? {
        if job.status == JobStatus::Queued {
            job.status = JobStatus::Cancelled;
            job.finished_at = Some(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
            job.message = "Cancelled before starting".into();
            state.store.put("jobs", &id, &job)?;
        }
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn read_image(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let image = state
        .store
        .get::<crate::models::AcquiredImage>("images", &id)?
        .ok_or_else(|| ApiError {
            status: StatusCode::NOT_FOUND,
            message: "Not found.".into(),
        })?;
    let bytes = tokio::fs::read(&image.path).await.map_err(|_| ApiError {
        status: StatusCode::NOT_FOUND,
        message: "Not found.".into(),
    })?;
    let content_type = match Path::new(&image.path)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    };
    Ok((
        [(CACHE_CONTROL, "no-cache"), (CONTENT_TYPE, content_type)],
        bytes,
    )
        .into_response())
}

async fn read_files(State(state): State<AppState>) -> Result<Json<FilesState>, ApiError> {
    let mut files = Vec::new();
    let outputs = state
        .store
        .output_history()?
        .into_iter()
        .chain(state.store.outputs()?)
        .collect::<Vec<_>>();
    let images = state.store.images()?;
    let profiles = state.store.profiles()?;
    let sources = state.store.sources()?;
    for (folder, kind) in [
        ("outputs", FileFolder::Outputs),
        ("cache", FileFolder::Cache),
    ] {
        let directory = state.store.root().join(folder);
        let directory_metadata = match tokio::fs::symlink_metadata(&directory).await {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => metadata,
            Ok(_) => {
                return Err(ApiError::bad_request("Invalid storage directory."));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(ApiError {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    message: error.to_string(),
                });
            }
        };
        let _ = directory_metadata;
        let mut entries = tokio::fs::read_dir(&directory)
            .await
            .map_err(|error| ApiError {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: error.to_string(),
            })?;
        while let Some(entry) = entries.next_entry().await.map_err(|error| ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        })? {
            let metadata = match tokio::fs::symlink_metadata(entry.path()).await {
                Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                    metadata
                }
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(ApiError {
                        status: StatusCode::INTERNAL_SERVER_ERROR,
                        message: error.to_string(),
                    });
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            if folder == "outputs" && name.contains(".clean.") {
                continue;
            }
            let path = entry.path();
            let output = outputs
                .iter()
                .find(|output| Path::new(&output.path) == path);
            let image = images.iter().find(|image| Path::new(&image.path) == path);
            let modified_at = metadata
                .modified()
                .unwrap_or(std::time::UNIX_EPOCH)
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let modified_at = DateTime::from_timestamp(modified_at, 0)
                .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            files.push(FileEntry {
                folder: kind.clone(),
                name,
                bytes: metadata.len(),
                modified_at,
                label: output
                    .and_then(|output| {
                        profiles
                            .iter()
                            .find(|profile| profile.id == output.profile_id)
                            .map(|profile| profile.name.clone())
                    })
                    .or_else(|| {
                        image.and_then(|image| {
                            sources
                                .iter()
                                .find(|source| source.id == image.source_id)
                                .map(|source| source.name.clone())
                        })
                    }),
                observation_time: output
                    .map(|output| output.target_time.clone())
                    .or_else(|| image.map(|image| image.observation_time.clone())),
                preview: output
                    .map(|output| {
                        format!(
                            "/api/outputs/{}/history/{}",
                            output.profile_id, output.job_id
                        )
                    })
                    .or_else(|| image.map(|image| format!("/api/images/{}", image.id))),
            });
        }
    }
    files.sort_by(|left, right| right.modified_at.cmp(&left.modified_at));
    Ok(Json(FilesState {
        files,
        locked: active_jobs(&state)?,
    }))
}

async fn delete_file(
    State(state): State<AppState>,
    AxumPath((folder, name)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if active_jobs(&state)? {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            message: "Wait for active jobs and source tests before deleting files.".into(),
        });
    }
    if !matches!(folder.as_str(), "cache" | "outputs")
        || name.is_empty()
        || matches!(name.as_str(), "." | "..")
        || name.contains(['/', '\\', '\0'])
    {
        return Err(ApiError::bad_request("Invalid filename."));
    }
    let directory = state.store.root().join(&folder);
    let directory_metadata = tokio::fs::symlink_metadata(&directory)
        .await
        .map_err(|error| ApiError {
            status: StatusCode::NOT_FOUND,
            message: if error.kind() == std::io::ErrorKind::NotFound {
                "Not found.".into()
            } else {
                error.to_string()
            },
        })?;
    if !directory_metadata.is_dir() || directory_metadata.file_type().is_symlink() {
        return Err(ApiError::bad_request("Invalid storage directory."));
    }
    let path = directory.join(&name);
    let metadata = tokio::fs::symlink_metadata(&path)
        .await
        .map_err(|error| ApiError {
            status: StatusCode::NOT_FOUND,
            message: if error.kind() == std::io::ErrorKind::NotFound {
                "Not found.".into()
            } else {
                error.to_string()
            },
        })?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(ApiError::bad_request("Only regular files can be deleted."));
    }
    tokio::fs::remove_file(&path)
        .await
        .map_err(|error| ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        })?;

    for output in state
        .store
        .output_history()?
        .into_iter()
        .chain(state.store.outputs()?)
    {
        if Path::new(&output.path) == path {
            if !output.job_id.is_empty() {
                state.store.delete("outputHistory", &output.job_id)?;
            }
            if state
                .store
                .get::<crate::models::PublishedOutput>("outputs", &output.profile_id)?
                .is_some_and(|latest| Path::new(&latest.path) == path)
            {
                state.store.delete("outputs", &output.profile_id)?;
            }
            if let Some(clean_path) = output.clean_path {
                if Path::new(&clean_path).parent() == Some(directory.as_path()) {
                    match tokio::fs::remove_file(&clean_path).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(ApiError {
                                status: StatusCode::INTERNAL_SERVER_ERROR,
                                message: error.to_string(),
                            });
                        }
                    }
                }
            }
        }
    }
    for image in state.store.images()? {
        if Path::new(&image.path) == path {
            state.store.delete("images", &image.id)?;
            for mut source in state.store.sources()? {
                if source
                    .validation
                    .as_ref()
                    .is_some_and(|validation| validation.image_id.as_deref() == Some(&image.id))
                {
                    if let Some(validation) = &mut source.validation {
                        validation.image_id = None;
                    }
                    state.store.put("sources", &source.id, &source)?;
                }
            }
        }
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

fn active_jobs(state: &AppState) -> Result<bool, ApiError> {
    Ok(state
        .store
        .list::<Job>("jobs")?
        .into_iter()
        .any(|job| matches!(job.status, JobStatus::Queued | JobStatus::Running)))
}

fn validate_settings(settings: &Settings) -> Result<(), ApiError> {
    if !(1..=180).contains(&settings.poll_minutes) {
        return Err(ApiError::bad_request(
            "pollMinutes: Number must be between 1 and 180",
        ));
    }
    if !settings.cache_hours.is_finite() || !(1.0..=48.0).contains(&settings.cache_hours) {
        return Err(ApiError::bad_request(
            "cacheHours: Number must be between 1 and 48",
        ));
    }
    if !(1..=90).contains(&settings.log_days) {
        return Err(ApiError::bad_request(
            "logDays: Number must be between 1 and 90",
        ));
    }
    if !(1..=120).contains(&settings.process_timeout_minutes) {
        return Err(ApiError::bad_request(
            "processTimeoutMinutes: Number must be between 1 and 120",
        ));
    }
    if !(2..=300).contains(&settings.download_timeout_seconds) {
        return Err(ApiError::bad_request(
            "downloadTimeoutSeconds: Number must be between 2 and 300",
        ));
    }
    if !(1..=500).contains(&settings.max_download_mb) {
        return Err(ApiError::bad_request(
            "maxDownloadMb: Number must be between 1 and 500",
        ));
    }
    Ok(())
}

fn validate_source(source: &Source) -> Result<(), ApiError> {
    validate_id(&source.id)?;
    validate_length("name", &source.name, 1, 100)?;
    validate_length("satellite", &source.satellite, 1, 100)?;
    validate_length("region", &source.region, 0, 100)?;
    validate_length("username", &source.username, 0, 200)?;
    validate_length("password", &source.password, 0, 200)?;
    validate_length("location", &source.location, 0, 2048)?;
    validate_length("bucket", &source.bucket, 0, 100)?;
    validate_length("prefix", &source.prefix, 0, 1000)?;
    validate_length("pattern", &source.pattern, 0, 300)?;
    validate_length("timestampRegex", &source.timestamp_regex, 0, 300)?;
    validate_length("attribution", &source.attribution, 0, 500)?;
    validate_length("blocker", &source.blocker, 0, 1000)?;
    if !(-180.0..=180.0).contains(&source.longitude) {
        return Err(ApiError::bad_request(
            "longitude: Number must be between -180 and 180",
        ));
    }
    if !(-10.0..=10.0).contains(&source.longitude_adjustment) {
        return Err(ApiError::bad_request(
            "longitudeAdjustment: Number must be between -10 and 10",
        ));
    }
    if !(1..=180).contains(&source.cadence_minutes) {
        return Err(ApiError::bad_request(
            "cadenceMinutes: Number must be between 1 and 180",
        ));
    }
    if !(64..=30_000).contains(&source.expected_width) {
        return Err(ApiError::bad_request(
            "expectedWidth: Number must be between 64 and 30000",
        ));
    }
    if !(64..=30_000).contains(&source.expected_height) {
        return Err(ApiError::bad_request(
            "expectedHeight: Number must be between 64 and 30000",
        ));
    }
    if !source.brightness.is_finite() || !(0.1..=3.0).contains(&source.brightness) {
        return Err(ApiError::bad_request(
            "brightness: Number must be between 0.1 and 3",
        ));
    }
    if source
        .crop
        .iter()
        .any(|value| !value.is_finite() || !(0.0..=0.49).contains(value))
    {
        return Err(ApiError::bad_request("crop: Invalid crop values."));
    }
    Regex::new(&source.pattern)
        .map_err(|error| ApiError::bad_request(format!("pattern: {error}")))?;
    Regex::new(&source.timestamp_regex)
        .map_err(|error| ApiError::bad_request(format!("timestampRegex: {error}")))?;
    Ok(())
}

fn validate_profile(profile: &Profile) -> Result<(), ApiError> {
    validate_id(&profile.id)?;
    validate_length("name", &profile.name, 1, 100)?;
    validate_length("underlay", &profile.underlay, 1, 200)?;
    validate_length("tint", &profile.tint, 6, 6)?;
    if profile.source_ids.len() > 20 {
        return Err(ApiError::bad_request(
            "sourceIds: Array must contain at most 20 element(s)",
        ));
    }
    if profile.optional_source_ids.len() > 20 {
        return Err(ApiError::bad_request(
            "optionalSourceIds: Array must contain at most 20 element(s)",
        ));
    }
    if !(-180.0..=180.0).contains(&profile.longitude) {
        return Err(ApiError::bad_request(
            "longitude: Number must be between -180 and 180",
        ));
    }
    if ![0.5, 1.0, 2.0, 4.0].contains(&profile.resolution) {
        return Err(ApiError::bad_request("resolution: Invalid enum value."));
    }
    if !(1..=180).contains(&profile.tolerance_minutes) {
        return Err(ApiError::bad_request(
            "toleranceMinutes: Number must be between 1 and 180",
        ));
    }
    if !profile.brightness.is_finite() || !(0.1..=3.0).contains(&profile.brightness) {
        return Err(ApiError::bad_request(
            "brightness: Number must be between 0.1 and 3",
        ));
    }
    if !profile.saturation.is_finite() || !(0.0..=2.0).contains(&profile.saturation) {
        return Err(ApiError::bad_request(
            "saturation: Number must be between 0 and 2",
        ));
    }
    if !profile.haze.is_finite() || !(0.0..=1.0).contains(&profile.haze) {
        return Err(ApiError::bad_request(
            "haze: Number must be between 0 and 1",
        ));
    }
    if !profile.tint.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ApiError::bad_request("tint: Invalid string."));
    }
    for (index, id) in profile
        .source_ids
        .iter()
        .chain(&profile.optional_source_ids)
        .enumerate()
    {
        validate_id_at(&format!("sourceIds.{index}"), id)?;
    }
    Ok(())
}

fn validate_id(id: &str) -> Result<(), ApiError> {
    validate_id_at("id", id)
}

fn validate_id_at(field: &str, id: &str) -> Result<(), ApiError> {
    if id.is_empty()
        || id.len() > 80
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ApiError::bad_request(format!(
            "{field}: Invalid identifier."
        )));
    }
    Ok(())
}

fn validate_length(field: &str, value: &str, min: usize, max: usize) -> Result<(), ApiError> {
    let length = value.encode_utf16().count();
    if !(min..=max).contains(&length) {
        return Err(ApiError::bad_request(format!("{field}: Invalid length.")));
    }
    Ok(())
}

fn same_source_configuration(previous: &Source, next: &Source) -> bool {
    let mut previous = previous.clone();
    let mut next = next.clone();
    previous.validation = None;
    next.validation = None;
    previous.enabled = false;
    next.enabled = false;
    previous == next
}

fn blockers(profile: &Profile, sources: &[Source]) -> Vec<String> {
    if profile.projection == Projection::Disk
        && (profile.source_ids.len() != 1 || !profile.optional_source_ids.is_empty())
    {
        return vec!["Select exactly one satellite for a false-color disk.".into()];
    }
    if profile.source_ids.is_empty() {
        return vec!["Select at least one required source.".into()];
    }
    profile
        .source_ids
        .iter()
        .filter_map(|id| {
            let Some(source) = sources.iter().find(|source| source.id == *id) else {
                return Some(format!("Missing source {id}"));
            };
            if !source.enabled {
                Some(format!("{} is disabled", source.name))
            } else if !source
                .validation
                .as_ref()
                .is_some_and(|validation| validation.compatible)
            {
                Some(format!(
                    "{}: test and confirm clean geometry first",
                    source.name
                ))
            } else {
                None
            }
        })
        .collect()
}

fn underlays(root: &Path) -> Result<Vec<String>, ApiError> {
    let directory = root.join("bin").join("Resources");
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(ApiError {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: error.to_string(),
            });
        }
    };
    let mut names = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let path = Path::new(&name);
            let extension = path.extension()?.to_str()?;
            (name.starts_with("world.") && matches!(extension, "jpg" | "png")).then_some(name)
        })
        .collect::<Vec<_>>();
    names.sort();
    Ok(names)
}

fn job_summary(job: Job) -> JobSummary {
    JobSummary {
        job: JobSummaryFields {
            batch_id: job.batch_id,
            batch_day: job.batch_day,
            id: job.id,
            profile_id: job.profile_id,
            profile_name: job.profile_name,
            target_time: job.target_time,
            started_at: job.started_at,
            finished_at: job.finished_at,
            status: job.status,
            message: job.message,
            stage: job.stage,
            stage_started_at: job.stage_started_at,
            last_activity_at: job.last_activity_at,
            sources: job.sources,
        },
    }
}

fn output_summary(output: crate::models::PublishedOutput) -> OutputSummary {
    OutputSummary {
        output: OutputSummaryFields {
            profile_id: output.profile_id,
            job_id: output.job_id,
            published_at: output.published_at,
            projection: output.projection,
            target_time: output.target_time,
            observations: output.observations,
            width: output.width,
            height: output.height,
        },
        has_clean: Some(output.clean_path.is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request as HttpRequest;
    use tempfile::TempDir;
    use tower::ServiceExt;

    fn test_state(password: Option<&str>) -> (TempDir, AppState) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let state = AppState {
            store: Arc::new(store),
            root: Arc::new(directory.path().to_path_buf()),
            password: password.map(Arc::<str>::from),
            session_token: Arc::from("test-session-token"),
            public_access: false,
        };
        (directory, state)
    }

    async fn json(response: Response) -> serde_json::Value {
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn state_endpoint_exposes_wire_format_defaults_without_cache() {
        let (_directory, state) = test_state(None);
        let response = router(state)
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
        let body = json(response).await;
        assert_eq!(body["settings"]["pollMinutes"], 10);
        assert_eq!(body["profiles"].as_array().unwrap().len(), 2);
        assert!(body["profiles"][0].get("blockers").is_some());
        assert!(body["jobs"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn password_login_protects_state_until_session_cookie_is_set() {
        let (_directory, state) = test_state(Some("secret"));
        let app = router(state);
        let response = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method(Method::POST)
                    .uri("/api/login")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get(SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cookie.contains("gsicm_session=test-session-token"));

        let response = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/state")
                    .header(COOKIE, "gsicm_session=test-session-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn invalid_settings_and_unknown_api_paths_return_json_errors() {
        let (_directory, state) = test_state(None);
        let app = router(state);
        let invalid = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method(Method::PUT)
                    .uri("/api/settings")
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"pollMinutes":-1}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert!(
            json(invalid).await["error"]
                .as_str()
                .unwrap()
                .contains("pollMinutes")
        );

        let missing = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/unknown")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(json(missing).await["error"], "Unknown endpoint.");
    }
}
