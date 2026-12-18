use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Product {
    Raster,
    GoesAbi,
    Gk2aAmi,
    HimawariAhi,
    EumetviewIodc,
    ElektroL,
    ElektroRgb,
}

impl Default for Product {
    fn default() -> Self {
        Self::Raster
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Http,
    Ftp,
    Ftps,
    S3,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TimestampFormat {
    Compact,
    Iso,
    Julian,
    Minute,
    Elektro,
}

impl Default for TimestampFormat {
    fn default() -> Self {
        Self::Compact
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: String,
    pub name: String,
    pub satellite: String,
    pub region: String,
    pub enabled: bool,
    #[serde(default)]
    pub product: Product,
    pub transport: Transport,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    pub location: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "default_aws_region")]
    pub aws_region: String,
    #[serde(default = "default_pattern")]
    pub pattern: String,
    #[serde(default = "default_timestamp_regex")]
    pub timestamp_regex: String,
    #[serde(default)]
    pub timestamp_format: TimestampFormat,
    #[serde(default = "default_cadence")]
    pub cadence_minutes: u32,
    pub longitude: f64,
    #[serde(default)]
    pub longitude_adjustment: f64,
    #[serde(default)]
    pub crop: [f64; 4],
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_one")]
    pub brightness: f64,
    #[serde(default = "default_dimension")]
    pub expected_width: u32,
    #[serde(default = "default_dimension")]
    pub expected_height: u32,
    pub attribution: String,
    #[serde(default)]
    pub clean_confirmed: bool,
    #[serde(default)]
    pub blocker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<SourceValidation>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SourceValidation {
    pub at: String,
    pub compatible: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Projection {
    Map,
    Globe,
    Disk,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    Jpg,
    Png,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub optional_source_ids: Vec<String>,
    pub projection: Projection,
    #[serde(default = "default_longitude")]
    pub longitude: f64,
    #[serde(default = "default_resolution")]
    pub resolution: f64,
    #[serde(default)]
    pub format: ImageFormat,
    #[serde(default = "default_tolerance")]
    pub tolerance_minutes: u32,
    pub underlay: String,
    #[serde(default = "default_one")]
    pub brightness: f64,
    #[serde(default = "default_saturation")]
    pub saturation: f64,
    #[serde(default = "default_tint")]
    pub tint: String,
    #[serde(default = "default_haze")]
    pub haze: f64,
}

impl Default for ImageFormat {
    fn default() -> Self {
        Self::Jpg
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_cadence")]
    pub poll_minutes: u32,
    #[serde(default = "default_cache_hours")]
    pub cache_hours: f64,
    #[serde(default = "default_log_days")]
    pub log_days: u32,
    #[serde(default = "default_process_timeout")]
    pub process_timeout_minutes: u32,
    #[serde(default = "default_download_timeout")]
    pub download_timeout_seconds: u32,
    #[serde(default = "default_download_size")]
    pub max_download_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            poll_minutes: default_cadence(),
            cache_hours: default_cache_hours(),
            log_days: default_log_days(),
            process_timeout_minutes: default_process_timeout(),
            download_timeout_seconds: default_download_timeout(),
            max_download_mb: default_download_size(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub key: String,
    pub observation_time: String,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AcquiredImage {
    pub id: String,
    pub source_id: String,
    pub observation_time: String,
    pub acquired_at: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub hash: String,
    pub remote_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nominal_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Geometry {
    pub longitude: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SourceProgressStatus {
    Waiting,
    Fetching,
    Ready,
    Skipped,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JobSourceProgress {
    pub source_id: String,
    pub name: String,
    pub optional: bool,
    pub status: SourceProgressStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum JobStage {
    Acquiring,
    Preparing,
    Composing,
    Publishing,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_day: Option<String>,
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub target_time: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    pub status: JobStatus,
    pub message: String,
    pub logs: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<JobStage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<JobSourceProgress>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub source_id: String,
    pub satellite: String,
    pub time: String,
    pub attribution: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PublishedOutput {
    pub profile_id: String,
    pub job_id: String,
    pub path: String,
    pub published_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clean_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<Projection>,
    pub target_time: String,
    pub observations: Vec<Observation>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuthState {
    pub required: bool,
    pub authenticated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManagerState {
    pub sources: Vec<Source>,
    pub profiles: Vec<ProfileWithBlockers>,
    pub settings: Settings,
    pub jobs: Vec<JobSummary>,
    pub outputs: Vec<OutputSummary>,
    pub underlays: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_job: Option<String>,
    pub locked: bool,
    pub testing_source_ids: Vec<String>,
    pub can_run_jobs: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileWithBlockers {
    #[serde(flatten)]
    pub profile: Profile,
    pub blockers: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JobSummary {
    #[serde(flatten)]
    pub job: JobSummaryFields,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JobSummaryFields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_day: Option<String>,
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub target_time: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    pub status: JobStatus,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<JobStage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<JobSourceProgress>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutputSummary {
    #[serde(flatten)]
    pub output: OutputSummaryFields,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_clean: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutputSummaryFields {
    pub profile_id: String,
    pub job_id: String,
    pub published_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<Projection>,
    pub target_time: String,
    pub observations: Vec<Observation>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FileFolder {
    Outputs,
    Cache,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub folder: FileFolder,
    pub name: String,
    pub bytes: u64,
    pub modified_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FilesState {
    pub files: Vec<FileEntry>,
    pub locked: bool,
}

fn default_aws_region() -> String {
    "us-east-1".into()
}

fn default_pattern() -> String {
    ".*".into()
}

fn default_timestamp_regex() -> String {
    r"(\d{8}T\d{6}Z)".into()
}

fn default_cadence() -> u32 {
    10
}

fn default_one() -> f64 {
    1.0
}

fn default_dimension() -> u32 {
    5424
}

fn default_longitude() -> f64 {
    180.0
}

fn default_resolution() -> f64 {
    4.0
}

fn default_tolerance() -> u32 {
    30
}

fn default_saturation() -> f64 {
    0.7
}

fn default_tint() -> String {
    "1b3f66".into()
}

fn default_haze() -> f64 {
    0.6
}

fn default_cache_hours() -> f64 {
    2.0
}

fn default_log_days() -> u32 {
    7
}

fn default_process_timeout() -> u32 {
    15
}

fn default_download_timeout() -> u32 {
    60
}

fn default_download_size() -> u32 {
    100
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn source_uses_existing_camel_case_json_and_schema_defaults() {
        let value = json!({
            "id": "goes-19",
            "name": "GOES-19 ABI C13",
            "satellite": "GOES-19",
            "region": "Americas",
            "enabled": true,
            "product": "goes-abi",
            "transport": "s3",
            "location": "ABI-L1b-RadF/",
            "longitude": -75.2,
            "attribution": "NOAA"
        });

        let source: Source = serde_json::from_value(value).unwrap();
        assert_eq!(source.cadence_minutes, 10);
        assert_eq!(source.aws_region, "us-east-1");
        assert_eq!(source.expected_width, 5424);
        assert_eq!(source.product, Product::GoesAbi);

        let encoded = serde_json::to_value(source).unwrap();
        assert_eq!(encoded["timestampRegex"], r"(\d{8}T\d{6}Z)");
        assert_eq!(encoded["expectedHeight"], 5424);
        assert!(encoded.get("timestamp_regex").is_none());
        assert!(encoded.get("validation").is_none());
    }

    #[test]
    fn profile_defaults_match_the_existing_json_contract() {
        let profile: Profile = serde_json::from_value(json!({
            "id": "globe",
            "name": "Pacific",
            "enabled": false,
            "sourceIds": [],
            "projection": "globe",
            "underlay": "world.jpg"
        }))
        .unwrap();

        assert_eq!(profile.longitude, 180.0);
        assert_eq!(profile.resolution, 4.0);
        assert_eq!(profile.tolerance_minutes, 30);
        assert_eq!(profile.format, ImageFormat::Jpg);
    }
}
