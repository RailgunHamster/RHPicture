use crate::capture::RectI;
use crate::image_ops::BgraImage;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};

const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PIN_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PersistedPinRecord {
    pub id: u64,
    pub image_file: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    pub opacity: u8,
    pub hidden: bool,
    pub click_through: bool,
}

impl Default for PersistedPinRecord {
    fn default() -> Self {
        Self {
            id: 0,
            image_file: String::new(),
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            scale: 1.0,
            opacity: 255,
            hidden: false,
            click_through: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PinStoreManifest {
    pub schema_version: u32,
    pub next_id: u64,
    pub pins: Vec<PersistedPinRecord>,
}

impl Default for PinStoreManifest {
    fn default() -> Self {
        Self {
            schema_version: 1,
            next_id: 1,
            pins: Vec::new(),
        }
    }
}

pub fn pins_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("pins")
}

pub fn default_pins_dir() -> PathBuf {
    pins_dir(&crate::config::data_dir())
}

pub fn manifest_path(dir: &Path) -> PathBuf {
    dir.join("pins.json")
}

pub fn image_filename(id: u64) -> String {
    format!("pin-{id}.png")
}

pub fn validate_image_filename(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', ':', '\0'])
        || !name.ends_with(".png")
    {
        return Err(format!("无效的贴图文件名：{name}"));
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建贴图缓存目录：{e}"))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let mut file = fs::File::create(&tmp).map_err(|e| format!("无法创建临时文件：{e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("无法写入文件：{e}"))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| format!("无法保存文件：{e}"))?;
    Ok(())
}

pub fn load_manifest(dir: &Path) -> PinStoreManifest {
    let path = manifest_path(dir);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return PinStoreManifest::default();
    };
    if !meta.file_type().is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return PinStoreManifest::default();
    }
    let Ok(bytes) = fs::read(&path) else {
        return PinStoreManifest::default();
    };
    let Ok(mut manifest) = serde_json::from_slice::<PinStoreManifest>(&bytes) else {
        return PinStoreManifest::default();
    };

    let mut seen_ids = HashSet::new();
    let mut max_id = 0u64;
    let mut clean_pins = Vec::with_capacity(manifest.pins.len());
    for mut rec in manifest.pins.drain(..) {
        if rec.id == 0 || !seen_ids.insert(rec.id) {
            continue;
        }
        if validate_image_filename(&rec.image_file).is_err() {
            continue;
        }
        if !rec.scale.is_finite() || rec.scale <= 0.0 {
            rec.scale = 1.0;
        } else {
            rec.scale = rec.scale.clamp(0.10, 8.0);
        }
        rec.opacity = rec.opacity.clamp(38, 255);
        max_id = max_id.max(rec.id);
        clean_pins.push(rec);
    }
    clean_pins.sort_by_key(|p| p.id);

    manifest.schema_version = 1;
    manifest.next_id = manifest.next_id.max(max_id.saturating_add(1)).max(1);
    manifest.pins = clean_pins;
    manifest
}

pub fn save_manifest(dir: &Path, manifest: &PinStoreManifest) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(manifest)
        .map_err(|e| format!("贴图清单序列化失败：{e}"))?;
    atomic_write(&manifest_path(dir), &bytes)
}

pub fn write_pin_image(dir: &Path, file_name: &str, image: &BgraImage) -> Result<(), String> {
    validate_image_filename(file_name)?;
    let png = image.to_png_bytes()?;
    atomic_write(&dir.join(file_name), &png)
}

pub fn read_pin_image_bytes(dir: &Path, file_name: &str) -> Option<Vec<u8>> {
    validate_image_filename(file_name).ok()?;
    let path = dir.join(file_name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > MAX_PIN_IMAGE_BYTES {
        return None;
    }
    fs::read(&path).ok()
}

pub fn delete_pin_image(dir: &Path, file_name: &str) {
    if validate_image_filename(file_name).is_ok() {
        let _ = fs::remove_file(dir.join(file_name));
    }
}

pub fn delete_all_images(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let is_pin_png = name.starts_with("pin-") && name.ends_with(".png");
        let is_tmp = name.ends_with(".tmp");
        if is_pin_png || is_tmp {
            let _ = fs::remove_file(&path);
        }
    }
}

pub fn cleanup_orphans(dir: &Path, manifest: &PinStoreManifest) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let referenced: HashSet<&str> = manifest
        .pins
        .iter()
        .map(|p| p.image_file.as_str())
        .collect();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.ends_with(".tmp") {
            let _ = fs::remove_file(&path);
        } else if name.starts_with("pin-") && name.ends_with(".png") && !referenced.contains(name) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Keeps a restored pin's exact multi-monitor coordinates if at least a 32×32 px handle is visible
/// on any active monitor; otherwise clamps it into the primary monitor so disconnected displays
/// never leave a pin stranded off-screen.
pub fn clamp_position_to_monitors(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    monitors: &[RectI],
) -> (i32, i32) {
    if monitors.is_empty() {
        return (x, y);
    }
    let w = w.max(1);
    let h = h.max(1);
    let pin_rect = RectI::new(x, y, x.saturating_add(w), y.saturating_add(h));
    let min_w = w.min(32);
    let min_h = h.min(32);

    for &m in monitors {
        let inter = pin_rect.intersect(m);
        if inter.width() >= min_w && inter.height() >= min_h {
            return (x, y);
        }
    }

    let primary = monitors
        .iter()
        .copied()
        .find(|m| m.contains(0, 0))
        .unwrap_or(monitors[0]);
    let max_x = (primary.right - min_w).max(primary.left);
    let max_y = (primary.bottom - min_h).max(primary.top);
    let cx = x.clamp(primary.left, max_x);
    let cy = y.clamp(primary.top, max_y);
    (cx, cy)
}

enum StoreCmd {
    WriteImage { file_name: String, image: BgraImage },
    WriteManifest(PinStoreManifest),
    DeleteImage(String),
    DeleteAll(PinStoreManifest),
    Flush(SyncSender<()>),
}

/// Single ordered background worker so PNG encoding & disk fsync never hitch the UI thread,
/// while guaranteeing strict per-file ordering and a synchronous shutdown barrier (`flush`).
pub struct PinStoreWorker {
    tx: Sender<StoreCmd>,
}

impl PinStoreWorker {
    pub fn start(dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<StoreCmd>();
        let _ = std::thread::Builder::new()
            .name("rhpicture-pin-store".into())
            .spawn(move || worker_loop(dir, rx));
        Self { tx }
    }

    pub fn write_image(&self, file_name: String, image: BgraImage) {
        let _ = self.tx.send(StoreCmd::WriteImage { file_name, image });
    }

    pub fn write_manifest(&self, manifest: PinStoreManifest) {
        let _ = self.tx.send(StoreCmd::WriteManifest(manifest));
    }

    pub fn delete_image(&self, file_name: String) {
        let _ = self.tx.send(StoreCmd::DeleteImage(file_name));
    }

    pub fn delete_all(&self, empty_manifest: PinStoreManifest) {
        let _ = self.tx.send(StoreCmd::DeleteAll(empty_manifest));
    }

    pub fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::sync_channel::<()>(1);
        if self.tx.send(StoreCmd::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv();
        }
    }
}

fn worker_loop(dir: PathBuf, rx: Receiver<StoreCmd>) {
    let mut pending: Option<StoreCmd> = None;
    loop {
        let cmd = match pending.take() {
            Some(c) => c,
            None => match rx.recv() {
                Ok(c) => c,
                Err(_) => break,
            },
        };

        match cmd {
            StoreCmd::WriteImage { file_name, image } => {
                let _ = write_pin_image(&dir, &file_name, &image);
            }
            StoreCmd::WriteManifest(mut manifest) => {
                // Coalesce consecutive manifest writes while preserving strict order around
                // image writes, deletes, and flush barriers.
                loop {
                    match rx.try_recv() {
                        Ok(StoreCmd::WriteManifest(newer)) => manifest = newer,
                        Ok(other) => {
                            pending = Some(other);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                let _ = save_manifest(&dir, &manifest);
            }
            StoreCmd::DeleteImage(file_name) => {
                delete_pin_image(&dir, &file_name);
            }
            StoreCmd::DeleteAll(manifest) => {
                delete_all_images(&dir);
                let _ = save_manifest(&dir, &manifest);
            }
            StoreCmd::Flush(ack) => {
                let _ = ack.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_image(w: u32, h: u32, fill: [u8; 4]) -> BgraImage {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            data.extend_from_slice(&fill);
        }
        BgraImage::from_bgra(w, h, data).unwrap()
    }

    #[test]
    fn manifest_and_image_roundtrip_and_sanitization() {
        let dir = std::env::temp_dir().join(format!(
            "rhpicture-pinstore-rt-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let img = sample_image(12, 8, [10, 20, 30, 255]);
        write_pin_image(&dir, &image_filename(3), &img).unwrap();

        let manifest = PinStoreManifest {
            schema_version: 1,
            next_id: 2, // intentionally lower than max id to verify self-healing
            pins: vec![
                PersistedPinRecord {
                    id: 3,
                    image_file: image_filename(3),
                    width: 12,
                    height: 8,
                    x: 120,
                    y: -40,
                    scale: 1.5,
                    opacity: 180,
                    hidden: true,
                    click_through: true,
                },
                PersistedPinRecord {
                    id: 4,
                    image_file: "../escape.png".into(),
                    ..Default::default()
                },
            ],
        };
        save_manifest(&dir, &manifest).unwrap();

        let loaded = load_manifest(&dir);
        assert_eq!(loaded.next_id, 4);
        assert_eq!(loaded.pins.len(), 1);
        assert_eq!(loaded.pins[0].id, 3);
        assert_eq!(loaded.pins[0].x, 120);
        assert_eq!(loaded.pins[0].y, -40);
        assert!(loaded.pins[0].hidden);
        assert!(loaded.pins[0].click_through);

        let png = read_pin_image_bytes(&dir, &loaded.pins[0].image_file).unwrap();
        let decoded = BgraImage::from_encoded_bytes(&png).unwrap();
        assert_eq!((decoded.width, decoded.height), (12, 8));
        assert_eq!(&decoded.data[0..4], &[10, 20, 30, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn worker_serializes_create_rotate_delete_and_flushes_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "rhpicture-pinstore-worker-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let worker = PinStoreWorker::start(dir.clone());
        let img1 = sample_image(6, 4, [1, 2, 3, 255]);
        let img1_rot = img1.rotate_90_cw();
        let img2 = sample_image(5, 5, [9, 8, 7, 255]);

        let rec1 = PersistedPinRecord {
            id: 1,
            image_file: image_filename(1),
            width: 4,
            height: 6,
            x: 100,
            y: 200,
            scale: 1.0,
            opacity: 255,
            hidden: false,
            click_through: false,
        };
        let rec2 = PersistedPinRecord {
            id: 2,
            image_file: image_filename(2),
            width: 5,
            height: 5,
            x: 300,
            y: 400,
            scale: 1.2,
            opacity: 200,
            hidden: true,
            click_through: false,
        };

        worker.write_image(image_filename(1), img1);
        worker.write_image(image_filename(1), img1_rot);
        worker.write_image(image_filename(2), img2);
        worker.write_manifest(PinStoreManifest {
            schema_version: 1,
            next_id: 3,
            pins: vec![rec1.clone(), rec2.clone()],
        });
        // Simulate manual delete of pin #1 while pin #2 remains permanently stored
        worker.delete_image(image_filename(1));
        worker.write_manifest(PinStoreManifest {
            schema_version: 1,
            next_id: 3,
            pins: vec![rec2.clone()],
        });
        worker.flush();

        assert!(!dir.join(image_filename(1)).exists());
        assert!(dir.join(image_filename(2)).exists());
        let loaded = load_manifest(&dir);
        assert_eq!(loaded.pins, vec![rec2]);

        // Manual delete all clears images and manifest
        worker.delete_all(PinStoreManifest {
            schema_version: 1,
            next_id: 3,
            pins: Vec::new(),
        });
        worker.flush();
        assert!(!dir.join(image_filename(2)).exists());
        assert!(load_manifest(&dir).pins.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_orphans_removes_unreferenced_pngs_and_tmp_files() {
        let dir = std::env::temp_dir().join(format!(
            "rhpicture-pinstore-orphans-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("pin-1.png"), b"keep").unwrap();
        fs::write(dir.join("pin-99.png"), b"orphan").unwrap();
        fs::write(dir.join("pins.json.tmp"), b"stale").unwrap();

        let manifest = PinStoreManifest {
            schema_version: 1,
            next_id: 2,
            pins: vec![PersistedPinRecord {
                id: 1,
                image_file: "pin-1.png".into(),
                ..Default::default()
            }],
        };
        cleanup_orphans(&dir, &manifest);

        assert!(dir.join("pin-1.png").exists());
        assert!(!dir.join("pin-99.png").exists());
        assert!(!dir.join("pins.json.tmp").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_position_keeps_visible_multimonitor_and_rescues_offscreen_pins() {
        let monitors = vec![
            RectI::new(0, 0, 1920, 1080),
            RectI::new(1920, 0, 3840, 1080),
        ];
        // Valid on secondary monitor -> preserved untouched
        assert_eq!(clamp_position_to_monitors(2400, 300, 400, 300, &monitors), (2400, 300));
        // Completely off-screen (disconnected 3rd monitor) -> rescued into primary
        let (rx, ry) = clamp_position_to_monitors(5000, 200, 400, 300, &monitors);
        assert!(rx >= 0 && rx <= 1920 - 32);
        assert_eq!(ry, 200);
    }
}
