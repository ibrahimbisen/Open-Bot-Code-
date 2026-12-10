//! Placement maths of the Dynamic Island, the agent dock and browser Picture in Picture, ported from
//! `src/main/dynamic-island-window.ts`, `src/main/agent-dock-window.ts` and
//! `src/main/browser-picture-in-picture-bounds.ts`. Coordinates are Electron's: logical points (DIP), one global space
//! whose origin is the top-left corner of the primary display, y down.
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }

    pub fn contains(&self, point: Point) -> bool {
        point.x >= f64::from(self.x)
            && point.y >= f64::from(self.y)
            && point.x < f64::from(self.x) + f64::from(self.width)
            && point.y < f64::from(self.y) + f64::from(self.height)
    }

    pub fn intersection_area(&self, other: &Rect) -> i64 {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        if right <= left || bottom <= top {
            return 0;
        }
        i64::from(right - left) * i64::from(bottom - top)
    }

    /// `distanceTo` of pointer-forwarding-gate.ts: the Chebyshev distance from the rectangle to the point.
    pub fn distance_to(&self, point: Point) -> f64 {
        let dx = (f64::from(self.x) - point.x).max(0.0).max(point.x - f64::from(self.x + self.width));
        let dy = (f64::from(self.y) - point.y).max(0.0).max(point.y - f64::from(self.y + self.height));
        dx.max(dy)
    }

    pub fn to_json(self) -> Value {
        json!({ "x": self.x, "y": self.y, "width": self.width, "height": self.height })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// Electron's `Display`, with the physical origin added so Windows and Linux can place a window in device pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    pub id: u64,
    pub label: String,
    pub bounds: Rect,
    pub work_area: Rect,
    pub scale_factor: f64,
    pub internal: bool,
    pub primary: bool,
    pub physical_origin: (i32, i32),
}

impl Display {
    /// A rectangle of this display's logical space in device pixels (Windows and Linux place windows this way, so a
    /// window on a display with another scale factor than the window's current one lands in the right place).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn to_physical(&self, rect: Rect) -> Rect {
        let scale = if self.scale_factor > 0.0 { self.scale_factor } else { 1.0 };
        let x = self.physical_origin.0 + js_round(f64::from(rect.x - self.bounds.x) * scale) as i32;
        let y = self.physical_origin.1 + js_round(f64::from(rect.y - self.bounds.y) * scale) as i32;
        Rect::new(x, y, js_round(f64::from(rect.width) * scale) as i32, js_round(f64::from(rect.height) * scale) as i32)
    }
}

/// JavaScript `Math.round`: halves go up (towards +infinity), also for negative numbers. (Not `(value + 0.5).floor()`:
/// that is 1 for the largest number below 0.5.)
pub fn js_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// `display.getDisplayMatching(rect)` (Chromium): the display with the largest intersection, else the primary one.
pub fn display_matching<'a>(displays: &'a [Display], rect: &Rect) -> Option<&'a Display> {
    let best = displays.iter().map(|display| (display.bounds.intersection_area(rect), display)).filter(|(area, _)| *area > 0).fold(
        None::<(i64, &Display)>,
        |best, (area, display)| match best {
            Some((best_area, _)) if best_area >= area => best,
            _ => Some((area, display)),
        },
    );
    best.map(|(_, display)| display).or_else(|| primary(displays))
}

pub fn primary(displays: &[Display]) -> Option<&Display> {
    displays.iter().find(|display| display.primary).or_else(|| displays.first())
}

pub const ISLAND_WINDOW_WIDTH: i32 = 614;
pub const ISLAND_WINDOW_HEIGHT: i32 = 380;
pub const ISLAND_COMPACT_WINDOW_HEIGHT: i32 = 50;
pub const ISLAND_COMPACT_WINDOW_HOVER_ROOM: i32 = 18;
pub const ISLAND_DEFAULT_COMPACT_HEIGHT: f64 = 32.0;

const NOTCH_REFERENCE_DISPLAY_WIDTH: f64 = 1512.0;
const NOTCH_REFERENCE_DISPLAY_HEIGHT: f64 = 982.0;
const NOTCH_REFERENCE_WIDTH: f64 = 185.0;
const NOTCH_REFERENCE_HEIGHT: f64 = 32.0;
const NOTCH_ASPECT_RATIO_TOLERANCE: f64 = 0.01;

/// `DynamicIslandNotchSize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct NotchSize {
    pub width: i32,
    pub height: i32,
}

/// The kind of the windows above other apps (`aboveAppsWindowKind`): an NSPanel on macOS, a tool window on Windows,
/// a shaped X11 window on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Panel,
    Tool,
    X11,
}

/// `dynamicIslandNotchSizeForDisplay`: only the built-in display of a Mac, and only when its shape is the shape of
/// the notched MacBook displays (the aspect ratio of 1512x982 within 1 %). The notch scales with the display width.
pub fn notch_size_for_display(display: &Display, macos: bool) -> Option<NotchSize> {
    if !macos || !display.internal {
        return None;
    }
    let (width, height) = (f64::from(display.bounds.width), f64::from(display.bounds.height));
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let reference = NOTCH_REFERENCE_DISPLAY_WIDTH / NOTCH_REFERENCE_DISPLAY_HEIGHT;
    if (width / height - reference).abs() > NOTCH_ASPECT_RATIO_TOLERANCE {
        return None;
    }
    let scale = width / NOTCH_REFERENCE_DISPLAY_WIDTH;
    Some(NotchSize {
        width: (js_round(NOTCH_REFERENCE_WIDTH * scale) as i32).max(16),
        height: (js_round(NOTCH_REFERENCE_HEIGHT * scale) as i32).max(32),
    })
}

/// `dynamicIslandCompactHeight` (packages/contracts): the compact island height for the notch and the height setting.
pub fn island_compact_height(notch_height: Option<i32>, height_percent: i32) -> i32 {
    let base = notch_height.map_or(ISLAND_DEFAULT_COMPACT_HEIGHT, f64::from);
    let scaled = js_round(base * f64::from(height_percent) / 100.0) as i32;
    notch_height.map_or(scaled, |notch| notch.max(scaled))
}

/// The top edge of the island window: the screen top for the macOS panel (it sits in the menu bar beside the notch),
/// the work-area top elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IslandTop {
    Screen,
    WorkArea,
}

pub fn island_top(kind: Option<WindowKind>) -> IslandTop {
    if kind == Some(WindowKind::Panel) { IslandTop::Screen } else { IslandTop::WorkArea }
}

/// `dynamicIslandWindowBounds`: the full (expanded) island window, centred on the display.
pub fn island_bounds(display: &Display, top: IslandTop) -> Rect {
    Rect::new(
        js_round(f64::from(display.bounds.x) + f64::from(display.bounds.width - ISLAND_WINDOW_WIDTH) / 2.0) as i32,
        if top == IslandTop::WorkArea { display.work_area.y } else { display.bounds.y },
        ISLAND_WINDOW_WIDTH,
        ISLAND_WINDOW_HEIGHT,
    )
}

/// `#windowBounds`: the compact island keeps only the top strip (compact height plus 18 points of hover room, at
/// least 50) so the rest of the screen top stays clickable. X11 windows keep the full size and use an input shape.
pub fn island_window_bounds(
    bounds: Rect,
    interactive: bool,
    kind: Option<WindowKind>,
    notch: Option<NotchSize>,
    height_percent: i32,
) -> Rect {
    if interactive || kind == Some(WindowKind::X11) {
        return bounds;
    }
    let compact = island_compact_height(notch.map(|notch| notch.height), height_percent);
    Rect { height: ISLAND_COMPACT_WINDOW_HEIGHT.max(compact + ISLAND_COMPACT_WINDOW_HOVER_ROOM), ..bounds }
}

/// `loadDynamicIslandRenderer`: the query of the island page (`surface`, `display`, `variant`, notch size).
pub fn island_query(display: &Display, linux: bool, macos: bool, variant: &str) -> String {
    let mode = if !linux && display.internal { "notch" } else { "island" };
    let mut query = format!("&surface=dynamic-island&display={mode}&variant={variant}");
    if let Some(notch) = notch_size_for_display(display, macos) {
        query.push_str(&format!("&notch-width={}&notch-height={}", notch.width, notch.height));
    }
    query
}

pub const DOCK_WINDOW_WIDTH: i32 = 502;
pub const DOCK_WINDOW_HEIGHT: i32 = 640;
pub const DOCK_SIZE_MIN: i32 = 70;
pub const DOCK_SIZE_MAX: i32 = 140;
pub const DOCK_SIZE_DEFAULT: i32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

/// `AgentDockExtent`: how far the dock content reaches inward and above/below the window middle (CSS pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    pub inward: i32,
    pub above: i32,
    pub below: i32,
}

/// `agentDockWindowHeight`.
pub fn dock_window_height(work_area: &Rect, zoom: f64) -> i32 {
    (js_round(f64::from(DOCK_WINDOW_HEIGHT) * zoom) as i32).min(work_area.height)
}

/// `agentDockWindowBounds`: the dock window on the left or right edge of the work area; `offset` (0..1) places it
/// between the top and the bottom.
pub fn dock_window_bounds(work_area: &Rect, edge: Edge, offset: f64, zoom: f64) -> Rect {
    let width = js_round(f64::from(DOCK_WINDOW_WIDTH) * f64::from(DOCK_SIZE_MAX) / 100.0) as i32;
    let height = dock_window_height(work_area, zoom);
    Rect::new(
        if edge == Edge::Left { work_area.x } else { work_area.x + work_area.width - width },
        js_round(f64::from(work_area.y) + f64::from(work_area.height - height) * offset) as i32,
        width,
        height,
    )
}

/// `fittedAgentDockBounds`: the macOS panel shrinks to its content so the rest of the edge stays clickable.
pub fn fitted_dock_bounds(full: Rect, edge: Edge, extent: Extent, zoom: f64) -> Rect {
    let width = full.width.min(1.max((f64::from(extent.inward) * zoom).ceil() as i32));
    let half = 1.max((f64::from(extent.above.max(extent.below)) * zoom).ceil() as i32);
    let trim = (0.max(full.height - half * 2)) / 2;
    Rect::new(
        if edge == Edge::Left { full.x } else { full.x + full.width - width },
        full.y + trim,
        width,
        full.height - trim * 2,
    )
}

/// `zoomedRect`: a CSS-pixel input rectangle of the dock page in window points at the page zoom.
pub fn zoomed_rect(rect: Rect, zoom: f64) -> Rect {
    let x = (f64::from(rect.x) * zoom).floor() as i32;
    let y = (f64::from(rect.y) * zoom).floor() as i32;
    Rect::new(
        x,
        y,
        (f64::from(rect.x + rect.width) * zoom).ceil() as i32 - x,
        (f64::from(rect.y + rect.height) * zoom).ceil() as i32 - y,
    )
}

/// The dock offset while it is dragged: where the window top is between the work-area top (0) and bottom (1).
pub fn dock_drag_offset(work_area: &Rect, window_height: i32, window_y: f64) -> f64 {
    let room = work_area.height - window_height;
    if room > 0 { ((window_y - f64::from(work_area.y)) / f64::from(room)).clamp(0.0, 1.0) } else { 0.5 }
}

pub const PIP_MIN_WIDTH: f64 = 300.0;
pub const PIP_MIN_HEIGHT: f64 = 220.0;
const PIP_DEFAULT_WIDTH: f64 = 420.0;
const PIP_DEFAULT_HEIGHT: f64 = 300.0;
const PIP_DISPLAY_MARGIN: f64 = 16.0;

/// `BrowserBounds` (finite numbers, not always whole).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub fn from_rect(rect: Rect) -> Self {
        Self { x: rect.x.into(), y: rect.y.into(), width: rect.width.into(), height: rect.height.into() }
    }

    fn intersects(&self, other: &Bounds) -> bool {
        self.x < other.x + other.width
            && self.x + self.width > other.x
            && self.y < other.y + other.height
            && self.y + self.height > other.y
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

/// `constrainBrowserPictureInPictureBounds`: the saved bounds on the display they touch (else the display of the main
/// window), at least 300x220, at most the work area; without saved bounds 420x300 in the bottom right corner, 16
/// points from the edges.
pub fn pip_bounds(saved: Option<Bounds>, main_window: Bounds, work_areas: &[Bounds]) -> Rect {
    let fallback = work_areas.first().copied().unwrap_or(main_window);
    let center = (main_window.x + main_window.width / 2.0, main_window.y + main_window.height / 2.0);
    let main_area = work_areas.iter().copied().find(|area| area.contains(center.0, center.1)).unwrap_or(fallback);
    let target = match saved {
        Some(saved) => work_areas.iter().copied().find(|area| saved.intersects(area)).unwrap_or(main_area),
        None => main_area,
    };
    let width = target.width.min(PIP_MIN_WIDTH.max(saved.map_or(PIP_DEFAULT_WIDTH, |saved| saved.width)));
    let height = target.height.min(PIP_MIN_HEIGHT.max(saved.map_or(PIP_DEFAULT_HEIGHT, |saved| saved.height)));
    let default_x = target.x + target.width - width - PIP_DISPLAY_MARGIN;
    let default_y = target.y + target.height - height - PIP_DISPLAY_MARGIN;
    let x = (target.x + target.width - width).min(target.x.max(saved.map_or(default_x, |saved| saved.x)));
    let y = (target.y + target.height - height).min(target.y.max(saved.map_or(default_y, |saved| saved.y)));
    Rect::new(js_round(x) as i32, js_round(y) as i32, js_round(width) as i32, js_round(height) as i32)
}

/// A stable display id where the platform gives none that Electron would give (Windows and Linux monitors are
/// known by name): FNV-1a of the name, kept within JavaScript's safe integers.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn display_id_from_name(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash & ((1 << 53) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u64, bounds: Rect, work_area: Rect, internal: bool) -> Display {
        Display {
            id,
            label: format!("Display {id}"),
            bounds,
            work_area,
            scale_factor: 2.0,
            internal,
            primary: id == 1,
            physical_origin: (bounds.x * 2, bounds.y * 2),
        }
    }

    fn macbook(width: i32, height: i32) -> Display {
        display(1, Rect::new(0, 0, width, height), Rect::new(0, 33, width, height - 33), true)
    }

    #[test]
    fn the_notch_follows_the_notched_macbook_displays() {
        assert_eq!(notch_size_for_display(&macbook(1512, 982), true), Some(NotchSize { width: 185, height: 32 }));
        assert_eq!(notch_size_for_display(&macbook(1728, 1117), true), Some(NotchSize { width: 211, height: 37 }));
        assert_eq!(notch_size_for_display(&macbook(1470, 956), true), Some(NotchSize { width: 180, height: 32 }));
        assert_eq!(notch_size_for_display(&macbook(1710, 1112), true), Some(NotchSize { width: 209, height: 36 }));
        assert_eq!(notch_size_for_display(&macbook(1800, 1169), true), Some(NotchSize { width: 220, height: 38 }));
        assert_eq!(notch_size_for_display(&macbook(1147, 745), true), Some(NotchSize { width: 140, height: 32 }));
    }

    #[test]
    fn displays_without_a_notch_get_none() {
        assert_eq!(notch_size_for_display(&macbook(1440, 900), true), None, "16:10 scaled mode hides the notch");
        assert_eq!(notch_size_for_display(&macbook(1512, 982), false), None, "not macOS");
        let external = display(2, Rect::new(1512, 0, 1512, 982), Rect::new(1512, 25, 1512, 957), false);
        assert_eq!(notch_size_for_display(&external, true), None, "not the built-in display");
        let ultrawide = display(3, Rect::new(0, 0, 3440, 1440), Rect::new(0, 25, 3440, 1415), false);
        assert_eq!(notch_size_for_display(&ultrawide, true), None);
        assert_eq!(notch_size_for_display(&macbook(0, 0), true), None);
    }

    #[test]
    fn the_compact_height_follows_the_notch_and_the_setting() {
        assert_eq!(island_compact_height(None, 100), 32);
        assert_eq!(island_compact_height(None, 75), 24);
        assert_eq!(island_compact_height(None, 125), 40);
        assert_eq!(island_compact_height(Some(37), 75), 37, "never below the notch");
        assert_eq!(island_compact_height(Some(37), 125), 46);
    }

    #[test]
    fn the_island_is_centred_at_the_top_of_each_display() {
        let notched = macbook(1512, 982);
        assert_eq!(island_bounds(&notched, IslandTop::Screen), Rect::new(449, 0, 614, 380));
        assert_eq!(island_bounds(&notched, IslandTop::WorkArea), Rect::new(449, 33, 614, 380));
        let left = display(2, Rect::new(-2560, -200, 2560, 1440), Rect::new(-2560, -175, 2560, 1415), false);
        assert_eq!(island_bounds(&left, IslandTop::Screen), Rect::new(-1587, -200, 614, 380));
        let odd = display(3, Rect::new(0, 0, 1513, 982), Rect::new(0, 0, 1513, 982), false);
        assert_eq!(island_bounds(&odd, IslandTop::Screen).x, 450, "Math.round(449.5) is 450");
        assert_eq!(island_top(Some(WindowKind::Panel)), IslandTop::Screen);
        assert_eq!(island_top(Some(WindowKind::Tool)), IslandTop::WorkArea);
        assert_eq!(island_top(Some(WindowKind::X11)), IslandTop::WorkArea);
    }

    #[test]
    fn the_compact_island_window_keeps_only_the_top_strip() {
        let full = Rect::new(449, 0, 614, 380);
        let notch = Some(NotchSize { width: 185, height: 32 });
        assert_eq!(island_window_bounds(full, false, Some(WindowKind::Panel), notch, 100), Rect::new(449, 0, 614, 50));
        assert_eq!(island_window_bounds(full, false, Some(WindowKind::Panel), notch, 125), Rect::new(449, 0, 614, 58));
        assert_eq!(island_window_bounds(full, false, Some(WindowKind::Tool), None, 75), Rect::new(449, 0, 614, 50));
        assert_eq!(island_window_bounds(full, true, Some(WindowKind::Panel), notch, 100), full);
        assert_eq!(island_window_bounds(full, false, Some(WindowKind::X11), None, 100), full, "X11 uses a shape");
    }

    #[test]
    fn the_island_page_query_names_the_display_mode() {
        let notched = macbook(1512, 982);
        assert_eq!(
            island_query(&notched, false, true, "production"),
            "&surface=dynamic-island&display=notch&variant=production&notch-width=185&notch-height=32"
        );
        let external = display(2, Rect::new(1512, 0, 2560, 1440), Rect::new(1512, 25, 2560, 1415), false);
        assert_eq!(island_query(&external, false, true, "dev"), "&surface=dynamic-island&display=island&variant=dev");
        let laptop = display(3, Rect::new(0, 0, 1920, 1080), Rect::new(0, 0, 1920, 1040), true);
        assert_eq!(
            island_query(&laptop, false, false, "production"),
            "&surface=dynamic-island&display=notch&variant=production",
            "a Windows laptop panel gets the notch look without a notch size"
        );
        assert_eq!(island_query(&laptop, true, false, "production"), "&surface=dynamic-island&display=island&variant=production");
    }

    #[test]
    fn the_dock_sits_on_the_chosen_edge_at_its_offset() {
        let area = Rect::new(0, 25, 1512, 957);
        assert_eq!(dock_window_bounds(&area, Edge::Right, 0.5, 1.0), Rect::new(809, 184, 703, 640));
        assert_eq!(dock_window_bounds(&area, Edge::Left, 0.0, 1.0), Rect::new(0, 25, 703, 640));
        assert_eq!(dock_window_bounds(&area, Edge::Left, 1.0, 1.0), Rect::new(0, 342, 703, 640));
        assert_eq!(dock_window_bounds(&area, Edge::Right, 0.5, 1.4).height, 896);
        assert_eq!(dock_window_bounds(&area, Edge::Right, 0.5, 1.6).height, 957, "never taller than the work area");
        let negative = Rect::new(-1920, -300, 1920, 1050);
        assert_eq!(dock_window_bounds(&negative, Edge::Right, 0.25, 0.7), Rect::new(-703, -149, 703, 448), "Math.round(-149.5) is -149");
    }

    #[test]
    fn the_panel_dock_fits_its_content() {
        let full = Rect::new(809, 184, 703, 640);
        let extent = Extent { inward: 72, above: 100, below: 140 };
        assert_eq!(fitted_dock_bounds(full, Edge::Right, extent, 1.0), Rect::new(1440, 364, 72, 280));
        assert_eq!(fitted_dock_bounds(full, Edge::Left, extent, 1.0), Rect::new(809, 364, 72, 280));
        assert_eq!(fitted_dock_bounds(full, Edge::Right, extent, 1.25), Rect::new(1422, 329, 90, 350));
        let wide = Extent { inward: 5000, above: 5000, below: 0 };
        assert_eq!(fitted_dock_bounds(full, Edge::Right, wide, 1.0), full);
        let empty = Extent { inward: 0, above: 0, below: 0 };
        assert_eq!(fitted_dock_bounds(full, Edge::Right, empty, 1.0), Rect::new(1511, 503, 1, 2));
    }

    #[test]
    fn input_rectangles_follow_the_page_zoom() {
        assert_eq!(zoomed_rect(Rect::new(10, 20, 30, 40), 1.0), Rect::new(10, 20, 30, 40));
        assert_eq!(zoomed_rect(Rect::new(10, 21, 31, 40), 1.25), Rect::new(12, 26, 40, 51));
        assert_eq!(zoomed_rect(Rect::new(3, 3, 3, 3), 0.7), Rect::new(2, 2, 3, 3));
    }

    #[test]
    fn a_drag_moves_the_offset_within_the_work_area() {
        let area = Rect::new(0, 25, 1512, 957);
        assert_eq!(dock_drag_offset(&area, 640, 25.0), 0.0);
        assert_eq!(dock_drag_offset(&area, 640, 342.0), 1.0);
        assert!((dock_drag_offset(&area, 640, 183.5) - 0.5).abs() < 1e-9);
        assert_eq!(dock_drag_offset(&area, 640, -500.0), 0.0);
        assert_eq!(dock_drag_offset(&area, 640, 5000.0), 1.0);
        assert_eq!(dock_drag_offset(&area, 957, 100.0), 0.5, "no room to move");
    }

    #[test]
    fn picture_in_picture_starts_in_the_corner_of_the_main_windows_display() {
        let left = Bounds { x: 0.0, y: 25.0, width: 1512.0, height: 957.0 };
        let right = Bounds { x: 1512.0, y: 0.0, width: 2560.0, height: 1415.0 };
        let main = Bounds { x: 1600.0, y: 100.0, width: 1200.0, height: 820.0 };
        assert_eq!(pip_bounds(None, main, &[left, right]), Rect::new(3636, 1099, 420, 300));
        let main_left = Bounds { x: 100.0, y: 100.0, width: 1200.0, height: 820.0 };
        assert_eq!(pip_bounds(None, main_left, &[left, right]), Rect::new(1076, 666, 420, 300));
    }

    #[test]
    fn saved_picture_in_picture_bounds_stay_on_their_display_and_within_limits() {
        let left = Bounds { x: 0.0, y: 25.0, width: 1512.0, height: 957.0 };
        let right = Bounds { x: 1512.0, y: 0.0, width: 2560.0, height: 1415.0 };
        let main = Bounds { x: 100.0, y: 100.0, width: 1200.0, height: 820.0 };
        let saved = Bounds { x: 2000.4, y: 50.6, width: 500.2, height: 350.5 };
        assert_eq!(pip_bounds(Some(saved), main, &[left, right]), Rect::new(2000, 51, 500, 351));
        let tiny = Bounds { x: 10.0, y: 30.0, width: 50.0, height: 40.0 };
        assert_eq!(pip_bounds(Some(tiny), main, &[left, right]), Rect::new(10, 30, 300, 220));
        let huge = Bounds { x: -50.0, y: -50.0, width: 9000.0, height: 9000.0 };
        assert_eq!(pip_bounds(Some(huge), main, &[left, right]), Rect::new(0, 25, 1512, 957));
        let gone = Bounds { x: 9000.0, y: 9000.0, width: 400.0, height: 300.0 };
        assert_eq!(pip_bounds(Some(gone), main, &[left, right]), Rect::new(1112, 682, 400, 300), "display removed");
        assert_eq!(pip_bounds(None, main, &[]), Rect::new(864, 604, 420, 300), "no displays: the main window area");
    }

    #[test]
    fn the_matching_display_has_the_largest_overlap() {
        let a = display(1, Rect::new(0, 0, 1512, 982), Rect::new(0, 25, 1512, 957), true);
        let b = display(2, Rect::new(1512, 0, 2560, 1440), Rect::new(1512, 25, 2560, 1415), false);
        let displays = [a.clone(), b.clone()];
        assert_eq!(display_matching(&displays, &Rect::new(1000, 100, 1200, 800)).map(|d| d.id), Some(2));
        assert_eq!(display_matching(&displays, &Rect::new(100, 100, 1200, 800)).map(|d| d.id), Some(1));
        assert_eq!(display_matching(&displays, &Rect::new(9000, 9000, 10, 10)).map(|d| d.id), Some(1), "primary");
    }

    #[test]
    fn logical_rectangles_become_device_pixels_per_display() {
        let mut secondary = display(2, Rect::new(1512, 0, 2560, 1440), Rect::new(1512, 25, 2560, 1415), false);
        secondary.scale_factor = 1.5;
        secondary.physical_origin = (3024, 0);
        assert_eq!(secondary.to_physical(Rect::new(1512, 0, 614, 50)), Rect::new(3024, 0, 921, 75));
        assert_eq!(secondary.to_physical(Rect::new(2000, 25, 703, 640)), Rect::new(3756, 38, 1055, 960));
    }

    #[test]
    fn display_ids_from_names_are_stable_safe_integers() {
        let id = display_id_from_name("\\\\.\\DISPLAY1");
        assert_eq!(id, display_id_from_name("\\\\.\\DISPLAY1"));
        assert_ne!(id, display_id_from_name("\\\\.\\DISPLAY2"));
        assert!(id < (1 << 53));
    }

    #[test]
    fn pointer_distance_is_zero_inside() {
        let rect = Rect::new(10, 10, 100, 50);
        assert!(rect.contains(Point { x: 10.0, y: 10.0 }));
        assert!(!rect.contains(Point { x: 110.0, y: 10.0 }));
        assert_eq!(rect.distance_to(Point { x: 50.0, y: 30.0 }), 0.0);
        assert_eq!(rect.distance_to(Point { x: 150.0, y: 30.0 }), 40.0);
        assert_eq!(rect.distance_to(Point { x: 0.0, y: 100.0 }), 40.0);
    }
}
