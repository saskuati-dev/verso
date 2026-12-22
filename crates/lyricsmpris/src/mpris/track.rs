//! What is known about the current track.

/// Track metadata from MPRIS player
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub length: Option<f64>,
    pub spotify_id: Option<String>,
    pub isrc: Option<String>,
    pub youtube_video_id: Option<String>,
    pub is_local: bool,
}
