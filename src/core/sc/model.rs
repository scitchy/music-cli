#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScTrackItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub webpage_url: String,
    pub duration_ms: Option<u64>,
    pub thumbnail: Option<String>,
}

/// Профиль вошедшего пользователя SoundCloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScUser {
    pub id: String,
    pub username: String,
    pub permalink_url: Option<String>,
    pub avatar_url: Option<String>,
    pub likes_count: u64,
    pub playlist_count: u64,
}

/// Плейлист (set) из библиотеки пользователя.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScPlaylist {
    pub id: String,
    pub title: String,
    pub author: String,
    pub track_count: u32,
    pub artwork_url: Option<String>,
}

/// Какая часть SoundCloud показана сейчас.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScView {
    #[default]
    Search,
    Feed,
    Playlists,
    PlaylistTracks,
    Likes,
}
