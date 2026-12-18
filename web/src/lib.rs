use std::cell::RefCell;
use std::collections::HashMap;

use gloo_net::http::Request;
use gsicm::models::{AuthState, ManagerState};
use leptos::mount::mount_to_body;
use leptos::prelude::*;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

thread_local! {
    static REFRESH_INTERVALS: RefCell<HashMap<i32, Closure<dyn FnMut()>>> =
        RefCell::new(HashMap::new());
}

async fn get_json<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let response = Request::get(path)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.ok() {
        return Err(format!("Manager returned HTTP {}.", response.status()));
    }
    response.json().await.map_err(|error| error.to_string())
}

async fn load_manager() -> Result<(AuthState, Option<ManagerState>), String> {
    let auth = get_json::<AuthState>("/api/auth").await?;
    let state = if auth.authenticated {
        Some(get_json::<ManagerState>("/api/state").await?)
    } else {
        None
    };
    Ok((auth, state))
}

#[component]
fn App() -> impl IntoView {
    let (auth, set_auth) = signal(None::<AuthState>);
    let (manager, set_manager) = signal(None::<ManagerState>);
    let (connection, set_connection) = signal("connecting".to_string());
    let (error, set_error) = signal(None::<String>);
    let (password, set_password) = signal(String::new());
    let (busy, set_busy) = signal(false);

    let refresh = move || {
        spawn_local(async move {
            match load_manager().await {
                Ok((new_auth, new_manager)) => {
                    set_auth.set(Some(new_auth));
                    set_manager.set(new_manager);
                    set_error.set(None);
                    set_connection.set("live".into());
                }
                Err(message) => {
                    set_error.set(Some(message));
                    set_connection.set("reconnecting".into());
                }
            }
        });
    };
    refresh();
    if let Some(window) = web_sys::window() {
        let callback = Closure::wrap(Box::new(move || refresh()) as Box<dyn FnMut()>);
        match window.set_interval_with_callback_and_timeout_and_arguments_0(
            callback.as_ref().unchecked_ref(),
            4_000,
        ) {
            Ok(interval_id) => {
                REFRESH_INTERVALS.with(|intervals| {
                    intervals.borrow_mut().insert(interval_id, callback);
                });
                on_cleanup(move || {
                    if let Some(window) = web_sys::window() {
                        window.clear_interval_with_handle(interval_id);
                    }
                    REFRESH_INTERVALS.with(|intervals| {
                        intervals.borrow_mut().remove(&interval_id);
                    });
                });
            }
            Err(error) => {
                set_error.set(Some(format!(
                    "Could not schedule dashboard refresh: {error:?}"
                )));
            }
        }
    } else {
        set_error.set(Some("Browser window is not available.".into()));
    }

    let submit_login = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let attempted_password = password.get();
        set_busy.set(true);
        spawn_local(async move {
            let result = async {
                let body = serde_json::json!({ "password": attempted_password }).to_string();
                let response = Request::post("/api/login")
                    .header("Content-Type", "application/json")
                    .body(body)
                    .map_err(|error| error.to_string())?
                    .send()
                    .await
                    .map_err(|error| error.to_string())?;
                if !response.ok() {
                    return Err("Incorrect password.".to_string());
                }
                Ok::<(), String>(())
            }
            .await;
            set_busy.set(false);
            match result {
                Ok(()) => {
                    set_password.set(String::new());
                    refresh();
                }
                Err(message) => set_error.set(Some(message)),
            }
        });
    };

    view! {
        <main class="shell">
            <header class="topbar">
                <div class="brand">
                    <div class="brand-mark">"GS"</div>
                    <div>
                        <h1>"GSICM"</h1>
                        <p>"Satellite imagery manager"</p>
                    </div>
                </div>
                <div class=move || format!("connection {}", connection.get())>
                    <span class="connection-dot"></span>
                    <span>{move || connection.get()}</span>
                </div>
            </header>
            {move || match auth.get() {
                None => view! { <div class="loading">"Connecting to manager…"</div> }.into_any(),
                Some(auth_state) if auth_state.required && !auth_state.authenticated => view! {
                    <div class="login-wrap">
                        <form class="login-card" on:submit=submit_login>
                            <h2>"Sign in"</h2>
                            <p>"Enter the local manager password to continue."</p>
                            <label for="password">"Password"</label>
                            <input
                                id="password"
                                type="password"
                                autocomplete="current-password"
                                prop:value=move || password.get()
                                on:input=move |event| set_password.set(event_target_value(&event))
                            />
                            <button type="submit" disabled=move || busy.get()>
                                {move || if busy.get() { "Signing in…" } else { "Sign in" }}
                            </button>
                            {move || error.get().map(|message| view! {
                                <p class="error">{message}</p>
                            })}
                        </form>
                    </div>
                }.into_any(),
                Some(_) => match manager.get() {
                    None => view! {
                        <div class="loading">
                            {move || error.get().unwrap_or_else(|| "Loading dashboard…".into())}
                        </div>
                    }.into_any(),
                    Some(state) => view! {
                        <nav class="nav" aria-label="Main navigation">
                            <a href="#overview">"Overview"</a>
                            <a href="#sources">"Sources"</a>
                            <a href="#profiles">"Profiles"</a>
                            <a href="#jobs">"Jobs"</a>
                            <a href="#files">"Files"</a>
                            <a href="#image-tools">"Image Tools"</a>
                            <a href="#settings">"Settings"</a>
                        </nav>
                        <section>
                            <div class="section-heading">
                                <div>
                                    <h2>"Overview"</h2>
                                    <p class="muted">"Manager status and configured profiles"</p>
                                </div>
                            </div>
                            <div class="stat-grid">
                                <Stat label="Sources" value=state.sources.len() />
                                <Stat label="Enabled profiles" value=state.profiles.iter().filter(|profile| profile.profile.enabled).count() />
                                <Stat label="Active jobs" value=state.jobs.iter().filter(|job| matches!(job.job.status, gsicm::models::JobStatus::Queued | gsicm::models::JobStatus::Running)).count() />
                                <Stat label="Composites" value=state.outputs.len() />
                            </div>
                            <div class="section-heading">
                                <div>
                                    <h2>"Profiles"</h2>
                                    <p class="muted">"Profile readiness and current blockers"</p>
                                </div>
                            </div>
                            <div class="profile-grid">
                                {state.profiles.iter().map(|profile| view! {
                                    <article class="profile-card">
                                        <header>
                                            <h3>{profile.profile.name.clone()}</h3>
                                            <span class=if profile.profile.enabled { "badge" } else { "badge disabled" }>
                                                {if profile.profile.enabled { "Enabled" } else { "Disabled" }}
                                            </span>
                                        </header>
                                        <p class="muted">
                                            {format!("{:?} · {} source(s)", profile.profile.projection, profile.profile.source_ids.len())}
                                        </p>
                                        {if profile.blockers.is_empty() {
                                            view! { <p class="muted">"Ready to run"</p> }.into_any()
                                        } else {
                                            view! {
                                                <ul class="blockers">
                                                    {profile.blockers.iter().map(|blocker| view! {
                                                        <li>{blocker.clone()}</li>
                                                    }).collect_view()}
                                                </ul>
                                            }.into_any()
                                        }}
                                    </article>
                                }).collect_view()}
                            </div>
                        </section>
                    }.into_any(),
                }
            }}
        </main>
    }
}

#[component]
fn Stat(label: &'static str, value: usize) -> impl IntoView {
    view! {
        <article class="stat-card">
            <span>{label}</span>
            <strong>{value}</strong>
        </article>
    }
}

#[wasm_bindgen(start)]
pub fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(App);
}
