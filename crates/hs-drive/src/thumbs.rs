//! Thumbnails for images and videos.
//!
//! - Generated in the background for every `file.created` event (consumer
//!   `drive-thumbnails`), and on demand when a thumbnail is requested before
//!   that happened (older files, a missed event).
//! - Images are decoded with the `image` crate (honouring EXIF orientation);
//!   formats it can't read (e.g. HEIC) and videos go through ffmpeg.
//! - Cached as JPEG in `<storage>/thumbs/`, keyed by the file's inode, mtime and
//!   size: renames and moves keep their thumbnail, a changed file gets a new one.
//!   Files that can't be thumbnailed get a `.none` marker so they aren't retried
//!   on every listing.

use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{bail, Context};
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
};
use hs_api_types::v1::{ApiError, Space, ThumbnailQuery, ThumbnailSize};
use hs_core::{
    auth::AuthUser,
    events::drive::FileCreated,
    http::{ApiPath, ApiQuery},
    AppError, AppResult,
};
use tokio::{fs, sync::Semaphore};
use tower::ServiceExt;
use tower_http::services::ServeFile;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{api::open_space, paths::DrivePath, shares, AppState};

const TAG: &str = "drive";
/// Durable consumer name for the background generator.
pub const CONSUMER: &str = "drive-thumbnails";
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest image (either side) the built-in decoder will open.
const MAX_IMAGE_SIDE: u32 = 30_000;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(thumbnail))
        .routes(routes!(shared_thumbnail))
}

/// Whether files of this type can have a thumbnail.
pub fn supported(mime: &str) -> bool {
    (mime.starts_with("image/") && mime != "image/svg+xml") || mime.starts_with("video/")
}

pub struct Thumbnailer {
    dir: PathBuf,
    ffmpeg: PathBuf,
    /// Bounds concurrent generation (decoding is CPU and memory heavy).
    permits: Semaphore,
}

impl Thumbnailer {
    pub fn new(dir: PathBuf, ffmpeg: PathBuf) -> Self {
        Self {
            dir,
            ffmpeg,
            permits: Semaphore::new(2),
        }
    }

    /// The cached thumbnail of `file`, generating it if needed. `None` when the
    /// file's type isn't supported or it couldn't be decoded.
    pub async fn get(
        &self,
        file: &Path,
        meta: &std::fs::Metadata,
        mime: &str,
        size: ThumbnailSize,
    ) -> anyhow::Result<Option<PathBuf>> {
        if !supported(mime) || !meta.is_file() {
            return Ok(None);
        }
        let key = format!(
            "{:x}-{:x}.{:x}-{:x}-{}",
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.len(),
            size.pixels()
        );
        let out = self.dir.join(format!("{key}.jpg"));
        let marker = self.dir.join(format!("{key}.none"));
        if fs::try_exists(&out).await? {
            return Ok(Some(out));
        }
        if fs::try_exists(&marker).await? {
            return Ok(None);
        }

        let _permit = self.permits.acquire().await?;
        if fs::try_exists(&out).await? {
            return Ok(Some(out)); // made while we waited
        }
        let tmp = self
            .dir
            .join(format!("{key}.{}.part.jpg", Uuid::now_v7().simple()));
        match self.generate(file, mime, size.pixels(), &tmp).await {
            Ok(()) => {
                fs::rename(&tmp, &out).await?;
                Ok(Some(out))
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp).await;
                tracing::debug!(file = %file.display(), error = %format!("{e:#}"), "no thumbnail");
                fs::write(&marker, b"").await?;
                Ok(None)
            }
        }
    }

    async fn generate(&self, src: &Path, mime: &str, px: u32, dest: &Path) -> anyhow::Result<()> {
        if mime.starts_with("image/") {
            let (src_owned, dest_owned) = (src.to_owned(), dest.to_owned());
            let decoded =
                tokio::task::spawn_blocking(move || image_thumbnail(&src_owned, px, &dest_owned))
                    .await?;
            match decoded {
                Ok(()) => return Ok(()),
                Err(e) => {
                    tracing::debug!(error = %format!("{e:#}"), "built-in decoder failed; trying ffmpeg")
                }
            }
            return self.ffmpeg_frame(src, px, dest, None).await;
        }
        // Videos: a frame a few seconds in skips black intros; short clips fall
        // back to the first frame.
        match self
            .ffmpeg_frame(src, px, dest, Some(Duration::from_secs(3)))
            .await
        {
            Ok(()) => Ok(()),
            Err(_) => self.ffmpeg_frame(src, px, dest, None).await,
        }
    }

    async fn ffmpeg_frame(
        &self,
        src: &Path,
        px: u32,
        dest: &Path,
        seek: Option<Duration>,
    ) -> anyhow::Result<()> {
        let mut cmd = tokio::process::Command::new(&self.ffmpeg);
        cmd.args(["-nostdin", "-hide_banner", "-v", "error", "-y"]);
        if let Some(seek) = seek {
            cmd.args(["-ss", &seek.as_secs().to_string()]);
        }
        cmd.arg("-i")
            .arg(src)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &format!(
                    "scale='min({px},iw)':'min({px},ih)':force_original_aspect_ratio=decrease"
                ),
                "-f",
                "image2",
                "-update",
                "1",
                "-c:v",
                "mjpeg",
                "-q:v",
                "4",
            ])
            .arg(dest)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::time::timeout(FFMPEG_TIMEOUT, cmd.output())
            .await
            .context("ffmpeg timed out")?
            .with_context(|| format!("running {}", self.ffmpeg.display()))?;
        if !output.status.success() {
            bail!(
                "ffmpeg failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        if fs::metadata(dest).await.map(|m| m.len()).unwrap_or(0) == 0 {
            bail!("ffmpeg produced no frame");
        }
        Ok(())
    }
}

/// Decode, orient, shrink (never enlarge) and encode as JPEG.
fn image_thumbnail(src: &Path, px: u32, dest: &Path) -> anyhow::Result<()> {
    use image::{codecs::jpeg::JpegEncoder, DynamicImage, ImageDecoder, ImageReader};

    let mut reader = ImageReader::open(src)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    if img.width() > px || img.height() > px {
        img = img.thumbnail(px, px);
    }
    let rgb = img.to_rgb8();
    let mut out = std::io::BufWriter::new(std::fs::File::create(dest)?);
    JpegEncoder::new_with_quality(&mut out, 80).encode_image(&rgb)?;
    std::io::Write::flush(&mut out)?;
    Ok(())
}

/// Background generator: small thumbnails for every new image and video.
/// Restarts its subscription if the bus goes away.
pub async fn run_worker(state: AppState) {
    loop {
        match state.events.subscribe::<FileCreated>(CONSUMER).await {
            Ok(mut sub) => {
                while let Some(delivery) = sub.next().await {
                    let event = delivery.event();
                    if supported(&event.mime_type) {
                        if let Err(e) = pregenerate(&state, event).await {
                            tracing::debug!(path = %event.path, error = %e, "thumbnail not generated");
                        }
                    }
                    delivery.ack().await;
                }
                tracing::warn!("thumbnail event stream ended; resubscribing");
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "can't subscribe to file events; retrying");
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn pregenerate(state: &AppState, event: &FileCreated) -> AppResult<()> {
    let user = event.owner.unwrap_or(event.actor);
    let root = state.storage.space(event.space, user).await?;
    let path = DrivePath::parse(&event.path)?;
    let (file, meta) = root.existing(&path).await?; // may be gone already
    state
        .thumbnailer
        .get(&file, &meta, &event.mime_type, ThumbnailSize::Small)
        .await?;
    Ok(())
}

/// Serve the thumbnail for `path` in `root`, or 404.
async fn respond(
    state: &AppState,
    root: &crate::storage::SpaceRoot,
    path: &DrivePath,
    size: ThumbnailSize,
    request: Request,
) -> AppResult<Response> {
    let (file, meta) = root.existing(path).await?;
    let mime = mime_guess::from_path(&file).first_or_octet_stream();
    let thumb = state
        .thumbnailer
        .get(&file, &meta, mime.essence_str(), size)
        .await?
        .ok_or_else(|| AppError::not_found("no thumbnail for this file"))?;
    let mut response = ServeFile::new(&thumb)
        .oneshot(request)
        .await
        .map_err(AppError::internal)?
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    Ok(response)
}

/// A JPEG thumbnail of an image or video (generated on first request if needed).
#[utoipa::path(get, path = "/drive/{space}/thumbnail", tag = TAG,
    security(("bearer" = [])),
    params(("space" = Space, Path), ThumbnailQuery),
    responses(
        (status = 200, description = "JPEG image", content_type = "image/jpeg"),
        (status = 404, description = "No such file, or no thumbnail possible for it", body = ApiError),
    ))]
async fn thumbnail(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(space): ApiPath<Space>,
    ApiQuery(query): ApiQuery<ThumbnailQuery>,
    request: Request,
) -> AppResult<Response> {
    let path = DrivePath::parse(&query.path)?;
    let root = open_space(&state, &claims, space, false).await?;
    respond(&state, &root, &path, query.size, request).await
}

/// Thumbnail of a shared file, or of a file in a shared folder. No account needed.
#[utoipa::path(get, path = "/drive/public/{token}/thumbnail", tag = "public",
    params(("token" = String, Path), ThumbnailQuery),
    responses(
        (status = 200, description = "JPEG image", content_type = "image/jpeg"),
        (status = 404, body = ApiError),
    ))]
async fn shared_thumbnail(
    State(state): State<AppState>,
    ApiPath(token): ApiPath<String>,
    ApiQuery(query): ApiQuery<ThumbnailQuery>,
    request: Request,
) -> AppResult<Response> {
    let target = shares::resolve(&state, &token, &query.path).await?;
    let response = respond(&state, &target.root, &target.path, query.size, request).await?;
    Ok(shares::public(response))
}
