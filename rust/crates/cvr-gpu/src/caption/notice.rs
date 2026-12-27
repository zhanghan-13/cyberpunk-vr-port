//! A short controller hint, composited in XR view space rather than in the
//! game's notification slot. DirectWrite runs on the existing HUD worker.
use super::{encode, Caption, Text};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 160;
const LIFETIME: Duration = Duration::from_secs(3);

pub struct Notice {
    text: String,
    columns: usize,
    pixels: OnceLock<Vec<u32>>,
}

#[derive(Default)]
struct Messages {
    temporary: Option<(Instant, Arc<Notice>)>,
    pinned: Option<Arc<Notice>>,
}

static CURRENT: Mutex<Messages> = Mutex::new(Messages { temporary: None, pinned: None });

impl Messages {
    // Keep the same Arc even while the label is hidden or still being
    // rasterized. The XR thread uses its identity to avoid another upload.
    fn label(
        &self,
        text: &str,
        columns: usize,
        enqueue: impl FnOnce(Arc<Notice>) -> bool,
    ) -> Option<Arc<Notice>> {
        let transient = self.temporary.as_ref().map(|(_, label)| label);
        for item in [self.pinned.as_ref(), transient].into_iter().flatten() {
            if item.text == text && item.columns == columns {
                return Some(item.clone());
            }
        }
        let label = Arc::new(Notice { text: text.to_owned(), columns, pixels: OnceLock::new() });
        enqueue(label.clone()).then_some(label)
    }

    fn pin(&mut self, text: Option<(&str, usize)>, enqueue: impl FnOnce(Arc<Notice>) -> bool) {
        if let Some((s, columns)) = text {
            if self.pinned.as_ref().is_some_and(|old| old.text == s && old.columns == columns) {
                return;
            }
            self.pinned = self.label(s, columns, enqueue);
        } else {
            self.pinned = None;
        }
    }

    fn visible_at(&self, now: Instant) -> Option<Arc<Notice>> {
        // Keep the ride hint readable until its replacement is ready. The
        // worker only fills its own pixels, so a late job cannot undo clear().
        if let Some((expires, line)) = &self.temporary {
            if now < *expires && line.pixels.get().is_some() {
                return Some(line.clone());
            }
        }
        self.pinned.as_ref().filter(|line| line.pixels.get().is_some()).cloned()
    }
}

/// The newest line supersedes any pending one. Repeating the same hint
/// extends its lifetime without redrawing or uploading the text again.
pub fn show(text: String, columns: usize) -> bool {
    let mut current = CURRENT.lock().unwrap_or_else(|p| p.into_inner());
    let Some(label) = current.label(&text, columns, crate::hud_panel::typeset_notice) else {
        return false;
    };
    current.temporary = Some((Instant::now() + LIFETIME, label));
    true
}

/// Keep one hint available through menus and temporary status messages.
/// Passing None removes only the pin, not a temporary confirmation.
pub fn pinned(text: Option<(&str, usize)>) {
    CURRENT.lock().unwrap_or_else(|p| p.into_inner()).pin(text, crate::hud_panel::typeset_notice);
}

pub fn clear() {
    *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = Messages::default();
}

pub fn visible() -> Option<Arc<Notice>> {
    CURRENT.lock().unwrap_or_else(|p| p.into_inner()).visible_at(Instant::now())
}

impl Notice {
    pub fn pixels(&self) -> Option<&[u32]> {
        self.pixels.get().map(Vec::as_slice)
    }

    pub(crate) fn typeset(&self) {
        // A single line can use more of the existing quad without moving
        // the prompt into the objective above it or the reticle below.
        let limit = if self.text.contains('\n') { 50.0 } else { 74.0 };
        let size = (1200.0 / (0.56 * self.columns.max(1) as f32)).min(limit);
        let mut caption = Caption {
            text: Text {
                lines: self.text.lines().take(2).enumerate()
                    .map(|(i, line)| (line.encode_utf16().collect(), i as f32 * 60.0))
                    .collect(),
                size,
                light: 1.0,
                locale: "zh-CN".encode_utf16().collect(),
                right_to_left: false,
            },
            ..Default::default()
        };
        // SAFETY: only this worker owns the text, DIB and software drawing context.
        let Some(light) = (unsafe { caption.typeset(WIDTH) }) else {
            cvr_host::log!("[comfort] failed to rasterize controller hint\n");
            return;
        };
        let mut pixels = vec![0; (WIDTH * HEIGHT) as usize];
        let y0 = (HEIGHT.saturating_sub(caption.height) / 2) as usize;
        // The view-space quad uses premultiplied sRGB. Keep the dark backing
        // translucent and only as wide as the message, including short lines.
        let pitch = WIDTH as usize;
        let mut left = pitch / 2;
        for (index, &value) in light.iter().enumerate() {
            if value > 0.01 {
                left = left.min(index % pitch).min(pitch - 1 - index % pitch);
            }
        }
        if left == pitch / 2 {
            return;
        }
        let pad = left.saturating_sub(32);
        for (src, dst) in light.chunks_exact(pitch).zip(pixels.chunks_exact_mut(pitch).skip(y0)) {
            for x in pad..pitch - pad {
                let level = encode(src[x]);
                let alpha = (180.0 + 75.0 * src[x]) as u8;
                dst[x] = u32::from_le_bytes([level, level, level, alpha]);
            }
        }
        let _ = self.pixels.set(pixels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(line: Arc<Notice>) -> bool {
        line.pixels.set(vec![1]).is_ok()
    }

    #[test]
    fn temporary_notice_yields_to_the_same_pinned_texture_after_three_seconds() {
        let now = Instant::now();
        let mut labels = Messages::default();
        labels.pin(Some(("乘车提示", 8)), ready);
        let ride = labels.visible_at(now).unwrap();
        labels.pin(Some(("乘车提示", 8)), |_| panic!("duplicate raster"));
        let status = labels.label("仅快进台词", 10, |_| true).unwrap();
        labels.temporary = Some((now + LIFETIME, status.clone()));
        assert!(Arc::ptr_eq(&labels.visible_at(now).unwrap(), &ride));
        assert!(ready(status.clone()));
        assert!(Arc::ptr_eq(&labels.visible_at(now).unwrap(), &status));
        // A menu can suppress drawing for any length of time.
        for t in [now + LIFETIME, now + Duration::from_secs(90)] {
            assert!(Arc::ptr_eq(&labels.visible_at(t).unwrap(), &ride));
        }
    }

    #[test]
    fn only_the_current_ride_hint_can_return_after_a_temporary_message() {
        let now = Instant::now();
        let mut labels = Messages::default();
        labels.pin(Some(("waiting", 7)), ready);
        let temporary = labels.label("status", 6, ready).unwrap();
        labels.temporary = Some((now + LIFETIME, temporary.clone()));
        labels.pin(Some(("ride available", 14)), ready);
        assert!(Arc::ptr_eq(&labels.visible_at(now).unwrap(), &temporary));
        assert_eq!(labels.visible_at(now + LIFETIME).unwrap().text, "ride available");
        labels.pin(None, |_| panic!("unpin allocated a texture"));
        assert!(Arc::ptr_eq(&labels.visible_at(now).unwrap(), &temporary));
        assert!(labels.visible_at(now + LIFETIME).is_none());
    }

    #[test]
    fn removing_an_in_flight_pin_cannot_resurrect_it_on_completion() {
        let mut labels = Messages::default();
        labels.pin(Some(("pending", 7)), |_| true);
        let job = labels.pinned.as_ref().unwrap().clone();
        labels.pin(Some(("pending", 7)), |_| panic!("duplicate pending job"));
        labels.pin(None, ready);
        assert!(ready(job));
        assert!(labels.visible_at(Instant::now()).is_none());
    }
}
