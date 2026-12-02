#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScTrackItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub webpage_url: String,
    pub duration_ms: Option<u64>,
    pub thumbnail: Option<String>,
}
