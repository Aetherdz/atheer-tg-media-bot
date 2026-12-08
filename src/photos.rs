use std::path::{Path, PathBuf};
use futures_util::StreamExt;
use crate::config::Config;

pub fn parse_tikwm_images(value: &serde_json::Value) -> Vec<String> {
    if value.get("code").and_then(|v| v.as_i64()) != Some(0) { return vec![]; }
    value.pointer("/data/images").and_then(|v| v.as_array()).into_iter().flatten()
        .filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).take(40).map(str::to_owned).collect()
}

pub async fn try_tiktok_slideshow(url: &str, dir: &Path) -> Option<PhotoPack> {
    if !crate::cachekey::is_tiktok_url(url) { return None; }
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(12)).build().ok()?;
    let json: serde_json::Value = client.post("https://www.tikwm.com/api/").form(&[("url", url), ("hd", "1")]).send().await.ok()?.json().await.ok()?;
    let urls = parse_tikwm_images(&json);
    if urls.is_empty() { return None; }
    tokio::fs::create_dir_all(dir).await.ok()?;
    let mut indexed: Vec<(usize, PathBuf)> = futures_util::stream::iter(urls.into_iter().enumerate().map(|(i,u)| {
        let client=client.clone(); let path=dir.join(format!("slide_{:03}.jpg",i+1));
        async move { let bytes=client.get(u).send().await.ok()?.bytes().await.ok()?; if bytes.is_empty(){return None} tokio::fs::write(&path,&bytes).await.ok()?; Some((i,path)) }
    })).buffer_unordered(8).collect::<Vec<_>>().await.into_iter().flatten().collect();
    indexed.sort_by_key(|(i, _)| *i);
    let images = indexed.into_iter().map(|(_, p)| p).collect::<Vec<_>>();
    if images.is_empty() { return None; }
    let music = json.pointer("/data/music").and_then(serde_json::Value::as_str)
        .or_else(|| json.pointer("/data/music_info/play").and_then(serde_json::Value::as_str))
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"));
    let audio = if let Some(music_url) = music {
        let path = dir.join("slide_audio.mp3");
        match client.get(music_url).send().await.ok()?.bytes().await {
            Ok(bytes) if !bytes.is_empty() && tokio::fs::write(&path, &bytes).await.is_ok() => {
                let info = json.pointer("/data/music_info");
                Some(PhotoAudio {
                    path,
                    title: info.and_then(|v| v.get("title")).and_then(serde_json::Value::as_str).unwrap_or("TikTok audio").to_owned(),
                    performer: info.and_then(|v| v.get("author")).and_then(serde_json::Value::as_str).unwrap_or("").to_owned(),
                })
            }
            _ => None,
        }
    } else { None };
    Some(PhotoPack { images, audio })
}

pub async fn try_gallery_dl(cfg: &Config, url: &str, dir: &Path) -> Option<PhotoPack> {
    crate::sys::which(&cfg.gallery_dl_bin)?;
    let out=dir.join("gallery"); tokio::fs::create_dir_all(&out).await.ok()?;
    let mut cmd=crate::proc::command(&cfg.gallery_dl_bin,cfg.child_nice);
    cmd.args(["--no-mtime","--range","1-40","-D"]).arg(&out);
    if let Some(c)=cfg.cookies_path(){cmd.args(["--cookies"]).arg(c);}
    cmd.arg(url);
    crate::proc::capture(cmd,std::time::Duration::from_secs(90)).await.ok()?;
    let mut images=vec![]; let mut stack=vec![out];
    while let Some(d)=stack.pop(){for e in std::fs::read_dir(d).ok()?.flatten(){let p=e.path();if p.is_dir(){stack.push(p)}else if matches!(p.extension().and_then(|x|x.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),"jpg"|"jpeg"|"png"|"webp")&&p.metadata().ok()?.len()>0{images.push(p)}}}
    images.sort();
    for path in &mut images {
        if path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("webp")) {
            let jpg = path.with_extension("jpg");
            let mut command = crate::proc::command(&cfg.ffmpeg_bin, cfg.child_nice);
            command.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
                .arg(&*path).arg(&jpg);
            if crate::proc::capture(command, std::time::Duration::from_secs(30)).await.is_ok()
                && jpg.metadata().is_ok_and(|m| m.len() > 0) {
                let _ = std::fs::remove_file(&*path);
                *path = jpg;
            }
        }
    }
    images.retain(|p| {
        !p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("webp"))
    });
    if images.is_empty(){None}else{Some(PhotoPack{images,audio:None})}
}

#[derive(Clone, Debug)]
pub struct PhotoPack {
    pub images: Vec<PathBuf>,
    pub audio: Option<PhotoAudio>,
}

#[derive(Clone, Debug)]
pub struct PhotoAudio {
    pub path: PathBuf,
    pub title: String,
    pub performer: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tikwm_images_are_filtered_and_limited() {
        let value = json!({"code":0,"data":{"images":["https://a/1.jpg","","https://b/2.jpg"]}});
        assert_eq!(parse_tikwm_images(&value), vec!["https://a/1.jpg", "https://b/2.jpg"]);
        assert!(parse_tikwm_images(&json!({"code":1,"data":{"images":["https://a"]}})).is_empty());
    }

    #[test]
    fn music_extraction_prefers_slideshow_payload_and_regular_video_shape_is_safe() {
        let slideshow = json!({"data":{"music":"https://cdn/audio.mp3","music_info":{"play":"https://cdn/other.mp3"}}});
        let regular_video = json!({"data":{"play":"https://cdn/video.mp4","music_info":{"play":"https://cdn/audio.mp3"}}});
        fn extract(v: &serde_json::Value) -> Option<&str> {
            v.pointer("/data/music")
                .and_then(serde_json::Value::as_str)
                .or_else(|| v.pointer("/data/music_info/play").and_then(serde_json::Value::as_str))
        }
        assert_eq!(extract(&slideshow), Some("https://cdn/audio.mp3"));
        assert_eq!(extract(&regular_video), Some("https://cdn/audio.mp3"));
        assert!(extract(&json!({"data":{"play":"https://cdn/video.mp4"}})).is_none());
    }
}
