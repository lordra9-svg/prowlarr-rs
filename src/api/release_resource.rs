use serde::Serialize;

use crate::models::Release;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseResource {
    pub guid: String,
    pub title: String,
    pub indexer_id: i64,
    pub indexer: String,
    pub size: i64,
    pub download_url: Option<String>,
    pub info_url: Option<String>,
    pub comment_url: Option<String>,
    pub publish_date: Option<String>,
    pub protocol: String,
    pub categories: Vec<i32>,
    pub seeders: Option<i32>,
    pub leechers: Option<i32>,
    pub magnet_url: Option<String>,
}

impl From<Release> for ReleaseResource {
    fn from(release: Release) -> Self {
        Self {
            guid: release.guid,
            title: release.title,
            indexer_id: release.indexer_id,
            indexer: release.indexer,
            size: release.size,
            download_url: release.download_url,
            info_url: release.info_url,
            comment_url: release.comment_url,
            publish_date: release.publish_date,
            protocol: release.protocol,
            categories: release.categories,
            seeders: release.seeders,
            leechers: release.leechers,
            magnet_url: release.magnet_url,
        }
    }
}
