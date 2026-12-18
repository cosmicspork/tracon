//! The waiting count on the app's icons, where the desktop has a place for it.
//!
//! One number: the decisions the interface's nav counts, which the window's
//! page hands over as it changes (`desktop_set_waiting`). Until a page has
//! said, or when the window shows something other than the node's interface,
//! the tray's own list of what is waiting stands in.
//!
//! - **macOS:** the Dock icon's badge, while the app is in the Dock (Settings ›
//!   General decides when it is), and the count beside the menu bar icon.
//! - **Linux:** the count drawn onto the tray icon, since Plasma does not show
//!   a tray item's label; and the taskbar entry's badge, sent as the Unity
//!   `LauncherEntry` signal that Plasma's task manager, Ubuntu's dock and
//!   Dash to Dock read. A desktop that reads neither shows nothing.

use std::sync::{Arc, Mutex};

use tauri::AppHandle;

use crate::{tray, State};

/// What the badge should say now. Nothing while the node cannot be reached:
/// a count read before it went away is not a count of anything.
pub fn waiting(state: &State) -> usize {
    if state.node_error.lock().unwrap().is_some() || !*state.connected.lock().unwrap() {
        return 0;
    }
    state
        .page_waiting
        .lock()
        .unwrap()
        .unwrap_or_else(|| state.queue.lock().unwrap().waiting.len())
}

/// The last count put on the icons, so an unchanged one is not redrawn on
/// every queue event.
static SHOWN: Mutex<Option<usize>> = Mutex::new(None);

/// Put the count on every icon this desktop has.
pub fn show(app: &AppHandle, state: &Arc<State>) {
    let count = waiting(state);
    {
        let mut shown = SHOWN.lock().unwrap();
        if *shown == Some(count) {
            return;
        }
        *shown = Some(count);
    }
    apply(app, count);
}

/// Put the last count back, for when macOS rebuilds the Dock tile: the app
/// leaves the Dock while its window is closed and comes back when it opens.
#[cfg(target_os = "macos")]
pub fn reapply(app: &AppHandle) {
    let shown = *SHOWN.lock().unwrap();
    if let Some(count) = shown {
        apply(app, count);
    }
}

fn apply(app: &AppHandle, count: usize) {
    tray::show_count(app, count);
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        if let Some(window) = app.get_webview_window("main") {
            let badge = (count > 0).then(|| i64::try_from(count).unwrap_or(i64::MAX));
            if let Err(e) = window.set_badge_count(badge) {
                eprintln!("tracon: could not badge the Dock icon: {e}");
            }
        }
    }
    #[cfg(target_os = "linux")]
    launcher_entry::send(count);
}

/// What a badge with no room for more says.
pub fn label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

/// The taskbar's badge on Linux, as the Unity launcher API has it.
///
/// Tauri's own `set_badge_count` goes through libunity and only once Unity
/// itself is running, which is never the case on Plasma, though Plasma reads
/// the same signal. So it is sent here, over the session bus the tray already
/// uses.
#[cfg(target_os = "linux")]
mod launcher_entry {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, OnceLock};

    use zbus::zvariant::Value;

    const PATH: &str = "/com/cosmicspork/tracon/LauncherEntry";
    const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

    /// Hand the count to the sender's thread: the bus may be slow to answer,
    /// and the tray must not wait for it.
    pub fn send(count: usize) {
        static SENDER: OnceLock<Option<mpsc::Sender<usize>>> = OnceLock::new();
        let sender = SENDER.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("tracon-badge".into())
                .spawn(move || run(rx))
                .ok()
                .map(|_| tx)
        });
        if let Some(sender) = sender {
            let _ = sender.send(count);
        }
    }

    fn run(counts: mpsc::Receiver<usize>) {
        let conn = match zbus::blocking::Connection::session() {
            Ok(conn) => conn,
            Err(e) => {
                eprintln!("tracon: no taskbar badge, the session bus is not there: {e}");
                return;
            }
        };
        // The connection stays open: a panel forgets an entry whose sender
        // has left the bus.
        let uri = format!("application://{}", desktop_id());
        while let Ok(mut count) = counts.recv() {
            // Only the latest of a burst matters.
            while let Ok(later) = counts.try_recv() {
                count = later;
            }
            let props: HashMap<&str, Value> = HashMap::from([
                (
                    "count",
                    Value::from(i64::try_from(count).unwrap_or(i64::MAX)),
                ),
                ("count-visible", Value::from(count > 0)),
            ]);
            if let Err(e) =
                conn.emit_signal(None::<&str>, PATH, INTERFACE, "Update", &(&uri, props))
            {
                eprintln!("tracon: could not badge the taskbar entry: {e}");
            }
        }
    }

    /// The desktop file the panel knows this app by. An AppImage that an
    /// integrator (AppImageLauncher, Gear Lever) put in the menu has a desktop
    /// file of its own naming, whose `Exec` runs that AppImage; otherwise it
    /// is the bundle's own.
    fn desktop_id() -> String {
        std::env::var("APPIMAGE")
            .ok()
            .and_then(|appimage| desktop_id_in(&application_dirs(), &appimage))
            .unwrap_or_else(|| "tracon.desktop".into())
    }

    /// `applications/` under each XDG data directory, the user's first.
    fn application_dirs() -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = dirs::data_dir().into_iter().collect();
        let system = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        dirs.extend(system.split(':').map(PathBuf::from));
        dirs.into_iter().map(|d| d.join("applications")).collect()
    }

    pub(super) fn desktop_id_in(dirs: &[PathBuf], appimage: &str) -> Option<String> {
        dirs.iter().find_map(|dir| {
            let entries = std::fs::read_dir(dir).ok()?;
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
                .find(|p| runs(p, appimage))
                .and_then(|p| Some(p.file_name()?.to_str()?.to_string()))
        })
    }

    fn runs(desktop_file: &Path, appimage: &str) -> bool {
        std::fs::read_to_string(desktop_file).is_ok_and(|text| {
            text.lines()
                .filter_map(|l| l.strip_prefix("Exec="))
                .any(|exec| exec.contains(appimage))
        })
    }
}

/// The colour of a badge drawn by the app itself: the interface's `--wait`.
/// Drawn on Linux only; macOS puts text beside a template icon instead.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const FILL: [u8; 3] = [0xd9, 0xa4, 0x41];
/// The digits on it: the interface's dark ground, readable on that amber.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const INK: [u8; 3] = [0x14, 0x15, 0x17];

/// Digits and `+`, five pixels wide and seven high, a row to a byte.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        '0' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        _ => return None,
    })
}

/// Draw `count` onto a square RGBA icon, as a pill in its top right corner
/// with a clear ring around it so it reads against the glyph. Nothing is
/// drawn for zero.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn draw(rgba: &mut [u8], size: u32, count: usize) {
    if count == 0 || size < 16 || rgba.len() < (size * size * 4) as usize {
        return;
    }
    let text = label(count);
    // Half the icon high; the digits at whatever whole scale fits in it.
    let height = (size / 2) as f32;
    let r = height / 2.0;
    let scale = ((height * 0.65) / 7.0).floor().max(1.0) as u32;
    let advance = 6 * scale;
    let text_w = advance * text.chars().count() as u32 - scale;
    let width = (text_w as f32 + r * 1.2).max(height).min(size as f32);
    let right = size as f32;
    let left = right - width;
    let cy = r;
    // The pill is the set of points within r of the segment joining its two
    // end circles' centres.
    let (x0, x1) = (left + r, right - r);
    let distance = |x: f32, y: f32| {
        let nearest = x.clamp(x0, x1);
        ((x - nearest).powi(2) + (y - cy).powi(2)).sqrt()
    };
    let ring = (size as f32 / 22.0).max(1.0);
    for y in 0..size {
        for x in 0..size {
            let d = distance(x as f32 + 0.5, y as f32 + 0.5);
            if d > r + ring + 1.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            // The ring: what the icon had there, faded out.
            let keep = (d - r - ring).clamp(0.0, 1.0);
            let cover = (r + 0.5 - d).clamp(0.0, 1.0);
            let under = rgba[i + 3] as f32 / 255.0 * keep;
            let alpha = cover + under * (1.0 - cover);
            for c in 0..3 {
                let over = FILL[c] as f32 * cover;
                let below = rgba[i + c] as f32 * under * (1.0 - cover);
                rgba[i + c] = if alpha > 0.0 {
                    ((over + below) / alpha).round() as u8
                } else {
                    0
                };
            }
            rgba[i + 3] = (alpha * 255.0).round() as u8;
        }
    }
    let mut pen = (left + (width - text_w as f32) / 2.0).round() as u32;
    let top = (cy - (7 * scale) as f32 / 2.0).round() as u32;
    for c in text.chars() {
        if let Some(rows) = glyph(c) {
            for (row, bits) in rows.iter().enumerate() {
                for col in 0..5u32 {
                    if bits & (0b10000 >> col) == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = pen + col * scale + dx;
                            let y = top + row as u32 * scale + dy;
                            if x < size && y < size {
                                let i = ((y * size + x) * 4) as usize;
                                rgba[i..i + 3].copy_from_slice(&INK);
                                rgba[i + 3] = 255;
                            }
                        }
                    }
                }
            }
        }
        pen += advance;
    }
}

#[cfg(test)]
mod tests {
    use super::{draw, label, FILL, INK};

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn a_badge_has_room_for_two_digits_and_a_plus() {
        assert_eq!(label(7), "7");
        assert_eq!(label(42), "42");
        assert_eq!(label(99), "99");
        assert_eq!(label(100), "99+");
    }

    #[test]
    fn nothing_waiting_leaves_the_icon_as_it_was() {
        let mut icon = vec![7u8; 44 * 44 * 4];
        draw(&mut icon, 44, 0);
        assert!(icon.iter().all(|&b| b == 7));
    }

    #[test]
    fn the_count_sits_in_the_top_right_corner_and_leaves_the_rest() {
        let size = 44;
        let mut icon = vec![0u8; (size * size * 4) as usize];
        // An opaque black glyph everywhere, as the template icon is.
        for px in icon.chunks_mut(4) {
            px[3] = 255;
        }
        draw(&mut icon, size, 3);
        // Bottom left is untouched.
        assert_eq!(pixel(&icon, size, 2, size - 3), [0, 0, 0, 255]);
        // The badge's edge, beside the digit, is the fill colour.
        let edge = pixel(&icon, size, size - 3, 11);
        assert_eq!(&edge[..3], &FILL);
        assert_eq!(edge[3], 255);
        // And the digit is drawn in ink somewhere inside it.
        let inked = (0..22)
            .flat_map(|y| (22..size).map(move |x| (x, y)))
            .any(|(x, y)| pixel(&icon, size, x, y) == [INK[0], INK[1], INK[2], 255]);
        assert!(inked, "no digit was drawn");
    }

    #[test]
    fn a_wide_count_stays_inside_the_icon() {
        let size = 44;
        let mut icon = vec![0u8; (size * size * 4) as usize];
        draw(&mut icon, size, 1234);
        // Drawn, and nothing panicked indexing past the edge.
        assert!(icon.chunks(4).any(|px| px[3] == 255));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_integrated_appimage_is_found_by_the_desktop_file_that_runs_it() {
        let dir = std::env::temp_dir().join(format!("tracon-badge-{}", std::process::id()));
        let apps = dir.join("applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("other.desktop"),
            "[Desktop Entry]\nExec=/usr/bin/other %U\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("appimagekit_abc-tracon.desktop"),
            "[Desktop Entry]\nName=tracon\nExec=\"/home/me/Apps/tracon_0.80.0_amd64.AppImage\" %U\n",
        )
        .unwrap();
        let found = super::launcher_entry::desktop_id_in(
            &[dir.join("missing"), apps.clone()],
            "/home/me/Apps/tracon_0.80.0_amd64.AppImage",
        );
        assert_eq!(found.as_deref(), Some("appimagekit_abc-tracon.desktop"));
        let none = super::launcher_entry::desktop_id_in(&[apps], "/elsewhere/tracon.AppImage");
        assert_eq!(none, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
