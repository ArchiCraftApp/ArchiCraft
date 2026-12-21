//! Plan views (VIEW-010, VIEW-014, DSP-004, DSP-014, SEL-001…SEL-004).
//!
//! The plan is generated from the 3D bodies by the geometry crate; this view
//! draws it with egui's anti-aliased painter: cut outlines heavier than
//! projected lines, overhead lines dashed, cut fills from the materials.
//! Points go through the point-input service (`crate::input`, INP-001): the
//! view offers its surface, translates egui events and draws the result.

use std::sync::Arc;

use archicraft_geometry::plan::{
    FillMesh, PickMode, PickTolerance, PlanDrawing, SelectionArea, SelectionShape, polygon_rings,
};
use archicraft_model::glam::DVec2;
use archicraft_model::units::{NumberFormat, UnitSettings};
use archicraft_model::{
    AnchorPos, Command, DrawingScale, Element, ElementId, LockCause, Project, StoreyId, Text, TextAlign,
};
use egui::epaint::Vertex;
use egui::{
    Align2, Color32, CursorIcon, Event, FontId, Key, Mesh, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui,
};

use super::annotation_draw::{LaidOutText, TextBlock, layout_text, paint};
use super::area::{AreaInput, AreaShape, AreaStep};
use super::camera::{Camera2d, ZoomHistory};
use super::handles::{handle_shapes, hover_shapes};
use super::transfer::{self, TransferMode};
use crate::commands::{CommandId, view_keys};
use crate::document::Document;
use crate::input::{
    ConstraintReference, CursorState, Effect, Expect, Frame2d, Guide, GuideShape, Hovered, InputConsumer, InputContext,
    InputSettings, KeyInput, Modifiers, Outcome, PointInput, PointerEvent, Resolved, SnapIndex, SnapKind, SurfaceFrame,
    TrackerMode, ViewSurface,
};
use crate::region::SelectionRegion;
use crate::tools::handles::{self, Handle, selection_handles};
use crate::tools::palette::{self as edit_palette, Palette as EditPalette};
use crate::tools::{TextEditor, ToolKind, ToolState};
use crate::tr;
use crate::workspace::{Consumer, InputFrames, Pane, Request, Workspace};

/// Per-view state of a plan view.
#[derive(Clone, Debug)]
pub struct PlanViewState {
    pub camera: Camera2d,
    /// The drawing scale of the view (VIEW-013, default 1:100). It is kept
    /// outside the camera, so that pan, zoom, fit and the zoom history never
    /// change it.
    pub scale: DrawingScale,
    pub zoom_history: ZoomHistory,
    fitted: bool,
    /// The area selection being drawn (SEL-003).
    area: Option<AreaInput>,
    /// Enter asked to close the polygon of the area selection (SEL-003).
    finish_area: bool,
    /// Where an Alt-drag of the selection region's outline started, while
    /// it moves the region (SEL-005).
    region_drag: Option<DVec2>,
    /// A press-drag on a handle started the reshape tool (EDT-009): the
    /// release places the part where the button goes up.
    handle_drag: bool,
    /// The elements in the selection region this plan drew marked last
    /// frame (SEL-005).
    pub region_marked: Vec<ElementId>,
    /// Where the view was drawn last frame, for view commands.
    pub last_rect: Rect,
    /// Last pick position and the index into its candidates (Tab cycling).
    pick: Option<(DVec2, usize)>,
    last_record: f64,
    /// The tracker text drawn last frame (INP-002).
    pub tracker: Option<String>,
    /// The snap glyph and the command state drawn last frame (INP-008).
    pub glyph: Option<(SnapKind, CursorState)>,
    /// The label drawn beside the cursor last frame: the tracker and the
    /// snap kind (INP-002, INP-008).
    pub label: Option<String>,
    /// The label drawn beside the hovered element last frame: its name and
    /// kind, what locks it and its place among the candidates under the
    /// cursor (SEL-001, ELM-013).
    pub hover_label: Option<String>,
    /// The division points of the hovered edge drawn as ticks last frame
    /// (INP-010).
    pub ticks: Vec<DVec2>,
    /// The preview outlines of the input in progress drawn last frame, each
    /// with whether it is closed (WAL-007).
    pub preview: Vec<(Vec<DVec2>, bool)>,
    /// The pending points of the input in progress marked last frame
    /// (UND-003).
    pub pending: Vec<DVec2>,
    /// The guides drawn dashed last frame (INP-006).
    pub guides: Vec<Guide>,
    /// The lines of the measurement drawn last frame (MEA-001).
    pub measure: Vec<Vec<DVec2>>,
    /// The plane point under the pointer last frame, for the coordinate
    /// readout of the view-control bar (INP-014).
    pub cursor: Option<DVec2>,
    /// The stamps of the spaces laid out this frame, in plan order (SPC-001).
    pub stamps: Vec<(ElementId, LaidOutText)>,
    /// The texts of the storey laid out this frame, in model order
    /// (ANN-007). Texts too small to read are left out.
    pub texts: Vec<(ElementId, LaidOutText)>,
    /// The quads of the selected texts drawn highlighted last frame
    /// (ANN-007, SEL-001).
    pub selected_texts: Vec<[Pos2; 4]>,
    /// The handles of the selected elements drawn last frame (ELM-013,
    /// SEL-008, EDT-009); empty above
    /// [`MAX_HANDLES`](crate::tools::handles::MAX_HANDLES).
    pub last_handles: Vec<Handle>,
    /// The handle under the cursor last frame, highlighted while the view
    /// selects (EDT-008): the part a click on it would edit.
    pub hovered_handle: Option<Handle>,
    /// A press in the view committed the open text editor (ANN-007): until
    /// the button is released, the press and its click do nothing else.
    editor_press: bool,
    /// What the last click of the selection tool hit, which the second
    /// click of a double-click acts on: the first click may have changed
    /// the panels around the view, moving the plan under the pointer. A
    /// click the selection tool does not take clears it.
    last_hit: Option<ElementId>,
    /// The screen rectangle of the open text editor last frame and its font
    /// size in points (ANN-007).
    pub editor: Option<(Rect, f32)>,
}

impl Default for PlanViewState {
    fn default() -> Self {
        Self {
            camera: Camera2d::default(),
            scale: DrawingScale::default(),
            zoom_history: ZoomHistory::default(),
            fitted: false,
            area: None,
            finish_area: false,
            region_drag: None,
            handle_drag: false,
            region_marked: Vec::new(),
            last_rect: Rect::NOTHING,
            pick: None,
            last_record: 0.0,
            tracker: None,
            glyph: None,
            label: None,
            hover_label: None,
            ticks: Vec::new(),
            preview: Vec::new(),
            pending: Vec::new(),
            guides: Vec::new(),
            measure: Vec::new(),
            cursor: None,
            stamps: Vec::new(),
            texts: Vec::new(),
            selected_texts: Vec::new(),
            last_handles: Vec::new(),
            hovered_handle: None,
            editor_press: false,
            last_hit: None,
            editor: None,
        }
    }
}

impl PlanViewState {
    /// The area selection being drawn in the view, if one is (SEL-003).
    pub fn area_input(&self) -> Option<&AreaInput> {
        self.area.as_ref()
    }

    /// Records the camera before a navigation step, at most twice a second
    /// so that one wheel gesture is one step.
    fn record(&mut self, now: f64) {
        if now - self.last_record > 0.5 {
            self.zoom_history.record(self.camera);
        }
        self.last_record = now;
    }

    /// Lays annotation text out at paper size for this view: at its drawing
    /// scale, seen through its camera where it was drawn last (VIEW-013,
    /// ANN-007).
    pub fn layout_text(&self, ctx: &egui::Context, text: &TextBlock) -> Option<LaidOutText> {
        layout_text(ctx, text, self.scale, &self.camera, self.last_rect)
    }

    pub fn fit(&mut self, rect: Rect, plan: &PlanDrawing) {
        self.zoom_history.record(self.camera);
        match plan.bounds() {
            Some((min, max)) => self.camera.fit(rect, min, max),
            None => self.camera.fit(rect, DVec2::new(-2.0, -2.0), DVec2::new(12.0, 10.0)),
        }
    }

    pub fn zoom_to(&mut self, rect: Rect, plan: &PlanDrawing, ids: &[ElementId]) {
        let bounds = ids
            .iter()
            .filter_map(|id| plan.element(*id)?.bounds())
            .reduce(|(lo, hi), (l, h)| (lo.min(l), hi.max(h)));
        if let Some((min, max)) = bounds {
            self.zoom_history.record(self.camera);
            let pad = DVec2::splat(1.0);
            self.camera.fit(rect, min - pad, max + pad);
        }
    }

    /// Zooms by `factor` (> 1 magnifies) about the centre of the view, as
    /// one step of previous zoom (VIEW-014).
    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom_history.record(self.camera);
        let rect = self.last_rect;
        self.camera.zoom_at(rect, rect.center(), factor);
    }

    pub fn previous_zoom(&mut self) {
        if let Some(c) = self.zoom_history.previous(self.camera) {
            self.camera = c;
        }
    }

    pub fn next_zoom(&mut self) {
        if let Some(c) = self.zoom_history.next(self.camera) {
            self.camera = c;
        }
    }
}

/// The surface of a plan view for point input (INP-001): the camera maps
/// screen pixels onto the storey's plane at its elevation.
#[derive(Clone, Copy, Debug)]
pub struct PlanSurface {
    pub camera: Camera2d,
    pub rect: Rect,
    pub elevation: f64,
}

impl ViewSurface for PlanSurface {
    fn to_plane(&self, screen: DVec2) -> Option<DVec2> {
        Some(
            self.camera
                .to_world(self.rect, Pos2::new(screen.x as f32, screen.y as f32)),
        )
    }

    fn to_screen(&self, plane: DVec2) -> DVec2 {
        let p = self.camera.to_screen(self.rect, plane);
        DVec2::new(f64::from(p.x), f64::from(p.y))
    }

    fn model_per_pixel(&self) -> f64 {
        1.0 / self.camera.scale
    }

    fn frame(&self) -> SurfaceFrame {
        SurfaceFrame::plan(self.elevation)
    }
}

/// What a plan view gives point input besides the consumer's step: the snap
/// targets of the storey, the tool's points entered so far and the settings,
/// from which each step's context is built (INP-001). The consumer is the
/// tool or a transient consumer such as placing the user origin.
struct PlanInput {
    storey: StoreyId,
    frame: SurfaceFrame,
    targets: Arc<SnapIndex>,
    pending: Vec<DVec2>,
    radius: f64,
    drag_threshold: f64,
    units: UnitSettings,
    number_format: NumberFormat,
    angle_increment_deg: f64,
    constraint_reference: ConstraintReference,
    snap_step: f64,
    tracker_xyz: bool,
    /// The selected elements, whose edges win among coincident ones
    /// (INP-010).
    selection: Vec<ElementId>,
    /// The division mode and scope (INP-010).
    input: InputSettings,
}

impl PlanInput {
    /// `click_distance` is how far in points the pointer moves before a
    /// press becomes a drag.
    fn new(ws: &mut Workspace, storey: StoreyId, surface: &PlanSurface, click_distance: f32) -> Self {
        // The points picked so far snap (INP-001): a wall chain's, or those
        // of a measurement in progress, so that a distance closes on its
        // start and an angle's leg ends on its vertex (MEA-001).
        let picked = match ws.tool.kind {
            ToolKind::Measure if ws.tool.measure.in_progress() => ws.tool.measure.points(),
            _ => &ws.tool.points[..],
        };
        let pending = if ws.active_consumer == Consumer::Tool && on_storey(ws.tool.input_storey(), storey) {
            picked.to_vec()
        } else {
            Vec::new()
        };
        Self {
            storey,
            frame: surface.frame(),
            targets: ws.snap_index(storey),
            pending,
            radius: f64::from(ws.prefs.snap_radius) * surface.model_per_pixel(),
            drag_threshold: f64::from(click_distance) * surface.model_per_pixel(),
            units: ws.doc.project.settings.units.clone(),
            number_format: ws.prefs.number_format(),
            angle_increment_deg: ws.prefs.angle_increment_deg,
            constraint_reference: ws.prefs.constraint_reference,
            snap_step: ws.prefs.snap_step,
            tracker_xyz: ws.prefs.tracker_xyz,
            selection: ws.selection.elements(),
            input: ws.prefs.input,
        }
    }

    /// The context of the current step of the active consumer, the tool or
    /// a transient one, with the user origin of `frames` (INP-014). Points
    /// entered on another storey are no reference in this view.
    fn ctx<'a>(
        &'a self,
        project: &'a Project,
        frames: InputFrames,
        active: &Consumer,
        tool: &ToolState,
    ) -> InputContext<'a> {
        let here = on_storey(active.storey(tool), self.storey);
        let consumer = active.get(tool);
        let step = consumer.step().filter(|_| here);
        InputContext {
            project,
            storey: self.storey,
            targets: &self.targets,
            pending: &self.pending,
            previous: consumer.reference_point().filter(|_| here),
            guides: &[],
            selection: &self.selection,
            input: self.input,
            expects: step.as_ref().map_or(Expect::Point, |s| s.expects),
            tracker: step.as_ref().map_or(TrackerMode::Relative, |s| s.tracker),
            tracker_xyz: self.tracker_xyz,
            radius: self.radius,
            drag_threshold: self.drag_threshold,
            units: &self.units,
            number_format: &self.number_format,
            angle_increment_deg: self.angle_increment_deg,
            constraint_reference: self.constraint_reference,
            // Construction grids (GRD-001) will orient the input frame.
            frame_rotation: 0.0,
            snap_step: self.snap_step,
            frame: self.frame,
            user_origin: frames.user_origin,
            marked: None,
        }
    }
}

/// Whether the input that started on `started` (none: not started) is on
/// `storey`.
fn on_storey(started: Option<StoreyId>, storey: StoreyId) -> bool {
    started.is_none_or(|s| s == storey)
}

fn screen(p: Pos2) -> DVec2 {
    DVec2::new(f64::from(p.x), f64::from(p.y))
}

pub(crate) fn modifiers(m: egui::Modifiers) -> Modifiers {
    Modifiers {
        shift: m.shift,
        command: m.command,
        alt: m.alt,
    }
}

/// Colours of the plan, for light and dark canvases.
struct Palette {
    paper: Color32,
    grid_minor: Color32,
    grid_major: Color32,
    cut: Color32,
    projected: Color32,
    overhead: Color32,
    reference: Color32,
    selection: Color32,
    hover: Color32,
    preview: Color32,
    snap: Color32,
    /// The selection region and the elements it marks (SEL-005): apart
    /// from the selection's blue by hue and drawn dashed, so that not only
    /// colour tells them apart (NFR-A11Y-003).
    region: Color32,
    /// The light tint of a space's area (SPC-001).
    space_tint: Color32,
    /// The colour of texts (ANN-007): the theme's text colour until pens
    /// give texts their own.
    text: Color32,
}

impl Palette {
    fn new(visuals: &egui::Visuals) -> Self {
        let text = visuals.text_color();
        if visuals.dark_mode {
            Self {
                paper: Color32::from_gray(30),
                grid_minor: Color32::from_gray(40),
                grid_major: Color32::from_gray(54),
                cut: Color32::from_gray(235),
                projected: Color32::from_gray(185),
                overhead: Color32::from_gray(120),
                reference: Color32::from_rgb(230, 90, 90),
                selection: Color32::from_rgb(70, 150, 255),
                hover: Color32::from_rgb(120, 170, 240),
                preview: Color32::from_rgb(255, 150, 50),
                snap: Color32::from_rgb(40, 200, 120),
                region: Color32::from_rgb(235, 120, 225),
                space_tint: Color32::from_rgba_unmultiplied(110, 160, 230, 24),
                text,
            }
        } else {
            Self {
                paper: Color32::WHITE,
                grid_minor: Color32::from_gray(241),
                grid_major: Color32::from_gray(224),
                cut: Color32::BLACK,
                projected: Color32::from_gray(70),
                overhead: Color32::from_gray(150),
                reference: Color32::from_rgb(200, 40, 40),
                selection: Color32::from_rgb(38, 115, 242),
                hover: Color32::from_rgb(110, 160, 245),
                preview: Color32::from_rgb(230, 120, 30),
                snap: Color32::from_rgb(20, 160, 90),
                region: Color32::from_rgb(165, 40, 155),
                space_tint: Color32::from_rgba_unmultiplied(70, 130, 220, 22),
                text,
            }
        }
    }
}

/// Line weights in screen points (DSP-004: cut heavier than projected).
const CUT_WIDTH: f32 = 1.8;
const PROJECTED_WIDTH: f32 = 0.9;
const HIGHLIGHT_WIDTH: f32 = 2.6;
/// A space's boundary is drawn thinner than projected lines (SPC-001).
const SPACE_WIDTH: f32 = 0.6;

/// The text size of a space's stamp in paper millimetres (SPC-001). Appendix
/// D has no value; proposed in archicraft-1fo.
pub const STAMP_SIZE_MM: f64 = 2.5;
/// The line spacing of a space's stamp as a multiple of its text size.
const STAMP_LINE_SPACING: f64 = 1.25;

/// The stamp of a space (SPC-001) as a text block: its lines centred on
/// the anchor at [`STAMP_SIZE_MM`].
fn stamp_block(lines: &[String], anchor: DVec2) -> TextBlock {
    TextBlock {
        content: lines.join("\n"),
        size_mm: STAMP_SIZE_MM,
        line_spacing: STAMP_LINE_SPACING,
        align: TextAlign::Center,
        anchor,
        anchor_pos: AnchorPos::Center,
        angle: 0.0,
    }
}

/// Lays out the stamps of `plan`'s spaces for this frame (SPC-001): name,
/// number and area in the project's area unit and the locale's number
/// format, at paper size at the view's drawing scale. Stamps too small to
/// read are left out.
fn layout_stamps(
    ctx: &egui::Context,
    plan: &PlanDrawing,
    state: &PlanViewState,
    units: &UnitSettings,
    nf: &NumberFormat,
) -> Vec<(ElementId, LaidOutText)> {
    plan.stamps
        .iter()
        .filter_map(|stamp| {
            let block = stamp_block(&stamp.lines(units, nf), stamp.anchor);
            Some((stamp.element, state.layout_text(ctx, &block)?))
        })
        .collect()
}

/// Annotation text laid out this frame with the element it belongs to:
/// space stamps or texts (SPC-001, ANN-007).
type LaidOutTexts = [(ElementId, LaidOutText)];

/// The visible texts of the plan view of `storey` in model order (ANN-007,
/// SEL-007).
fn storey_texts(project: &Project, storey: StoreyId) -> impl Iterator<Item = (ElementId, &Text)> {
    project
        .elements
        .values()
        .filter(move |e| project.is_visible(e))
        .filter_map(move |e| {
            let text = e.as_text()?;
            (text.view.plan_storey() == Some(storey)).then_some((e.id, text))
        })
}

/// A text as a block to lay out (ANN-007): its content at its size, the
/// override or else its style's, with its style's alignment and line
/// spacing, placed by its anchor, anchor position and angle. `None` if the
/// style is missing.
fn text_block(project: &Project, text: &Text) -> Option<TextBlock> {
    let style = project.text_style(text.style)?;
    Some(TextBlock {
        content: text.content.clone(),
        size_mm: text.effective_size_mm(style),
        line_spacing: style.line_spacing,
        align: style.align,
        anchor: text.anchor,
        anchor_pos: text.anchor_pos,
        angle: text.angle,
    })
}

/// Lays out the texts of `storey`'s plan view for this frame at paper size
/// at the view's drawing scale (ANN-007, VIEW-013). Texts too small to read
/// are left out, as is the text `editing` the inline editor shows.
fn layout_texts(
    ctx: &egui::Context,
    project: &Project,
    storey: StoreyId,
    state: &PlanViewState,
    editing: Option<ElementId>,
) -> Vec<(ElementId, LaidOutText)> {
    storey_texts(project, storey)
        .filter(|(id, _)| Some(*id) != editing)
        .filter_map(|(id, text)| Some((id, state.layout_text(ctx, &text_block(project, text)?)?)))
        .collect()
}

/// The texts of `storey`'s plan the area selection `on_screen` catches,
/// the area `world` in plan (ANN-007, SEL-003): a laid-out text by its quad
/// on screen ([`LaidOutText::in_shape`]), one too small to be laid out by
/// its anchor inside the area in plan.
fn texts_in_shape(
    project: &Project,
    storey: StoreyId,
    texts: &[(ElementId, LaidOutText)],
    on_screen: &SelectionArea,
    world: &SelectionArea,
) -> Vec<ElementId> {
    storey_texts(project, storey)
        .filter(|(id, text)| match texts.iter().find(|(t, _)| t == id) {
            Some((_, laid_out)) => laid_out.in_shape(on_screen),
            None => world.contains(text.anchor),
        })
        .map(|(id, _)| id)
        .collect()
}

/// What the plan of `storey` shows (SEL-004): the elements its drawing
/// draws, spaces included, then its texts; with `area`, only those the area
/// catches, a text by its anchor, since the size of a text on screen
/// depends on a view's zoom. Elements on hidden layers are not shown; view
/// filters are the caller's to apply (SEL-007). Texts are the only kind
/// without a body a plan draws today: each further one (dimensions,
/// markers, ANN-002) must be added here, or Select all and the selection
/// region leave it out.
pub(crate) fn plan_contents_in(doc: &mut Document, storey: StoreyId, area: Option<&SelectionArea>) -> Vec<ElementId> {
    let plan = doc.plan(storey);
    let mut ids = match area {
        Some(area) => plan.in_shape(area),
        None => plan.elements.iter().map(|e| e.id).collect(),
    };
    ids.extend(
        storey_texts(&doc.project, storey)
            .filter(|(_, text)| area.is_none_or(|area| area.contains(text.anchor)))
            .map(|(id, _)| id),
    );
    ids
}

/// The selection shape `shape` in plan on screen, through `to_screen`: a
/// rectangle stays one, as plan views do not turn.
fn shape_on_screen(shape: &SelectionShape, to_screen: impl Fn(DVec2) -> Pos2) -> SelectionShape {
    let on_screen = |p: DVec2| {
        let q = to_screen(p);
        DVec2::new(f64::from(q.x), f64::from(q.y))
    };
    match shape {
        SelectionShape::Rect(a, b) => SelectionShape::Rect(on_screen(*a), on_screen(*b)),
        SelectionShape::RotatedRect(corners) => SelectionShape::RotatedRect(corners.map(on_screen)),
        SelectionShape::Polygon(corners) => SelectionShape::Polygon(corners.iter().map(|p| on_screen(*p)).collect()),
    }
}

/// Draws an area selection's outline through the screen points `points`
/// (SEL-003), closed or open: solid when it takes what lies `fully` inside,
/// dashed otherwise, and tinted when `tinted`, as egui fills only convex
/// outlines such as the rectangles. A closed outline within 4 square points
/// draws nothing, so that the start of a drag does not flash.
fn draw_area(painter: &egui::Painter, points: &[Pos2], (closed, tinted): (bool, bool), fully: bool, color: Color32) {
    if Rect::from_points(points).area() <= 4.0 && closed {
        return;
    }
    let stroke = Stroke::new(1.0, color);
    let mut path = points.to_vec();
    if closed {
        if tinted {
            painter.add(Shape::convex_polygon(
                path.clone(),
                color.gamma_multiply(0.08),
                Stroke::NONE,
            ));
        }
        path.extend(points.first());
    }
    if fully {
        painter.add(Shape::line(path, stroke));
    } else {
        painter.extend(Shape::dashed_line(&path, stroke, 5.0, 4.0));
    }
}

/// The width of the selection region's outline in screen points: thicker
/// than the area selection's, which it must not be taken for (SEL-005).
const REGION_WIDTH: f32 = 2.2;

/// Draws the selection region where this plan shows it (SEL-005), `by`
/// further while an Alt-drag moves it, and marks the elements in it that
/// the plan of `storey` draws and lets select (SEL-007): a thick dashed
/// outline with a light tint, and dashed outlines of the elements, so that
/// neither looks like the selection's solid highlight. Returns the marked
/// elements.
fn draw_region(
    painter: &egui::Painter,
    (rect, camera): (Rect, &Camera2d),
    plan: &PlanDrawing,
    texts: &[(ElementId, LaidOutText)],
    ws: &mut Workspace,
    (storey, by): (StoreyId, DVec2),
    palette: &Palette,
) -> Vec<ElementId> {
    let Some(region) = ws.selection_region.as_ref().filter(|r| r.shows_on(storey)) else {
        return Vec::new();
    };
    let points: Vec<Pos2> = region
        .shape
        .corners()
        .iter()
        .map(|p| camera.to_screen(rect, *p + by))
        .collect();
    let tinted = !matches!(region.shape, SelectionShape::Polygon(_));
    let marked: Vec<ElementId> = ws
        .region_members()
        .into_iter()
        .filter(|id| plan.element(*id).is_some() || plan.stamp(*id).is_some() || texts.iter().any(|(t, _)| t == id))
        .filter(|id| {
            let element = ws.doc.project.element(*id);
            element.is_some_and(|e| ws.is_selectable(e, Pane::Plan(storey)))
        })
        .collect();
    let stroke = Stroke::new(HIGHLIGHT_WIDTH * 0.75, palette.region);
    for &id in &marked {
        for (mut line, closed) in element_lines(rect, camera, plan, texts, id).0 {
            if closed {
                line.extend(line.first().copied());
            }
            painter.extend(Shape::dashed_line(&line, stroke, 4.0, 3.0));
        }
    }
    let mut outline = points.clone();
    outline.extend(points.first().copied());
    if tinted {
        painter.add(Shape::convex_polygon(
            points,
            palette.region.gamma_multiply(0.07),
            Stroke::NONE,
        ));
    }
    painter.extend(Shape::dashed_line(
        &outline,
        Stroke::new(REGION_WIDTH, palette.region),
        9.0,
        5.0,
    ));
    marked
}

/// How far from a line a pick still hits it, in screen points (SEL-002,
/// Appendix D.1); nodes hit within the snap radius.
pub const PICK_TOLERANCE_PX: f64 = 4.0;

/// The label beside the element under the cursor in a plan (SEL-001,
/// ELM-013): its name and kind; what locks it, the element itself, its
/// layer by name or both, if anything does; and with several candidates
/// under the cursor the highlighted one's `place`, counted from one, among
/// them, with the key that cycles them if one is bound.
pub fn hover_label(
    project: &Project,
    element: &Element,
    place: Option<(usize, usize)>,
    next_key: Option<String>,
) -> String {
    let mut lines = vec![tr!(
        "view-plan-hover",
        name = element.name.as_str(),
        kind = tr!(element.tag().label_key())
    )];
    lines.extend(project.lock_cause(element).map(|cause| match cause {
        LockCause::Element => tr!("view-plan-hover-locked"),
        LockCause::Layer { name } => tr!("view-plan-hover-locked-layer", layer = name),
        LockCause::Both { layer } => tr!("view-plan-hover-locked-both", layer = layer),
    }));
    if let Some((index, count)) = place {
        lines.push(match next_key {
            Some(key) => tr!("view-plan-hover-cycle", index = index, count = count, key = key),
            None => tr!("view-plan-hover-place", index = index, count = count),
        });
    }
    lines.join("\n")
}

/// Elements under the plan point `world` at the screen point `pos` of the
/// plan view `plan` draws, topmost first (SEL-001): the text under the
/// pointer, then the space whose stamp is under it, as texts and stamps are
/// drawn on top in that order, then the [candidates](PlanDrawing::candidates)
/// within `tolerance` that `mode` lets hit (SEL-002). Texts and stamps are
/// picked by their glyphs in either mode: they have no body to leave out.
/// Elements the view does not let select are left out (SEL-007,
/// [`Workspace::is_selectable`]), so that a click or hover reaches what
/// lies under them.
pub(crate) fn pick(
    ws: &Workspace,
    plan: &PlanDrawing,
    (stamps, texts): (&LaidOutTexts, &LaidOutTexts),
    (world, pos): (DVec2, Pos2),
    tolerance: PickTolerance,
    mode: PickMode,
) -> Vec<ElementId> {
    let mut candidates: Vec<ElementId> = texts
        .iter()
        .rev()
        .chain(stamps.iter().rev())
        .filter(|(_, text)| text.hit(pos))
        .map(|(id, _)| *id)
        .collect();
    for id in plan.candidates(world, tolerance, mode).into_iter().map(|c| c.id) {
        if !candidates.contains(&id) {
            candidates.push(id);
        }
    }
    if let Some(storey) = plan.storey {
        let project = &ws.doc.project;
        candidates.retain(|id| {
            project
                .element(*id)
                .is_some_and(|e| ws.is_selectable(e, Pane::Plan(storey)))
        });
    }
    candidates
}

fn fill_shape(fill: &FillMesh, color: Color32, to_screen: impl Fn(DVec2) -> Pos2) -> Shape {
    Shape::mesh(Mesh {
        vertices: fill
            .points
            .iter()
            .map(|p| Vertex {
                pos: to_screen(*p),
                uv: egui::epaint::WHITE_UV,
                color,
            })
            .collect(),
        indices: fill.triangles.iter().flatten().copied().collect(),
        ..Mesh::default()
    })
}

fn rgb(c: archicraft_model::Rgb) -> Color32 {
    let [r, g, b] = c.to_u8();
    Color32::from_rgb(r, g, b)
}

fn draw_grid(painter: &egui::Painter, rect: Rect, camera: &Camera2d, palette: &Palette) {
    // The finest power-of-ten spacing that keeps lines at least 12 points apart.
    let mut step = 0.01;
    while step * camera.scale < 12.0 {
        step *= 10.0;
    }
    let min = camera.to_world(rect, rect.left_bottom());
    let max = camera.to_world(rect, rect.right_top());
    let lines = ((max.x - min.x) / step) as i64 + ((max.y - min.y) / step) as i64;
    if lines > 2000 {
        return;
    }
    let major = |v: f64| ((v / step).round() as i64).rem_euclid(10) == 0;
    let mut x = (min.x / step).floor() * step;
    while x <= max.x {
        let color = if major(x) {
            palette.grid_major
        } else {
            palette.grid_minor
        };
        let sx = camera.to_screen(rect, DVec2::new(x, 0.0)).x;
        painter.line_segment(
            [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
            Stroke::new(1.0, color),
        );
        x += step;
    }
    let mut y = (min.y / step).floor() * step;
    while y <= max.y {
        let color = if major(y) {
            palette.grid_major
        } else {
            palette.grid_minor
        };
        let sy = camera.to_screen(rect, DVec2::new(0.0, y)).y;
        painter.line_segment(
            [Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)],
            Stroke::new(1.0, color),
        );
        y += step;
    }
    // Project origin (INP-014).
    let o = camera.to_screen(rect, DVec2::ZERO);
    painter.line_segment(
        [o, o + egui::vec2(24.0, 0.0)],
        Stroke::new(1.5, Color32::from_rgb(210, 60, 60)),
    );
    painter.line_segment(
        [o, o - egui::vec2(0.0, 24.0)],
        Stroke::new(1.5, Color32::from_rgb(60, 160, 60)),
    );
}

/// The user origin (INP-014): its X and Y axes with its rotation, dashed
/// and with a ring at the origin to tell it from the project origin.
fn draw_user_origin(painter: &egui::Painter, rect: Rect, camera: &Camera2d, frame: Frame2d) {
    let o = camera.to_screen(rect, frame.origin);
    let (sin, cos) = frame.rotation.sin_cos();
    // Screen Y points down.
    let x = egui::vec2(cos as f32, -sin as f32) * 28.0;
    let y = egui::vec2(-sin as f32, -cos as f32) * 28.0;
    for (axis, color) in [(x, Color32::from_rgb(210, 60, 60)), (y, Color32::from_rgb(60, 160, 60))] {
        painter.extend(Shape::dashed_line(&[o, o + axis], Stroke::new(1.5, color), 4.0, 3.0));
    }
    painter.circle_stroke(o, 4.0, Stroke::new(1.2, Color32::from_rgb(210, 60, 60)));
}

/// Draws the outline of element `id` highlighted with `stroke`: a text's
/// quad (ANN-007), a space's boundary (SPC-001), an element's cut outline
/// and lines. Returns the quad of a text.
fn element_outline(
    painter: &egui::Painter,
    rect: Rect,
    camera: &Camera2d,
    plan: &PlanDrawing,
    texts: &[(ElementId, LaidOutText)],
    id: ElementId,
    stroke: Stroke,
) -> Option<[Pos2; 4]> {
    let (lines, quad) = element_lines(rect, camera, plan, texts, id);
    for (points, closed) in lines {
        if closed {
            painter.add(Shape::closed_line(points, stroke));
        } else {
            painter.add(Shape::line(points, stroke));
        }
    }
    quad
}

/// Lines on screen, each with whether it is closed.
type ScreenLines = Vec<(Vec<Pos2>, bool)>;

/// The outline of the element `id` as the plan draws it, on screen: its
/// lines, each with whether it is closed, and for a text its quad.
fn element_lines(
    rect: Rect,
    camera: &Camera2d,
    plan: &PlanDrawing,
    texts: &[(ElementId, LaidOutText)],
    id: ElementId,
) -> (ScreenLines, Option<[Pos2; 4]>) {
    if let Some((_, text)) = texts.iter().find(|(t, _)| *t == id) {
        return (vec![(text.quad.to_vec(), true)], Some(text.quad));
    }
    let on_screen = |ring: &[DVec2]| ring.iter().map(|p| camera.to_screen(rect, *p)).collect::<Vec<_>>();
    let mut lines = Vec::new();
    if let Some(stamp) = plan.stamp(id) {
        lines.extend(stamp.boundary.iter().map(|ring| (on_screen(ring), true)));
    }
    if let Some(element) = plan.element(id) {
        for polygon in &element.cut {
            lines.extend(polygon_rings(polygon).iter().map(|ring| (on_screen(ring), true)));
        }
        for segment in element.projected.iter().chain(&element.overhead) {
            lines.push((on_screen(segment), false));
        }
    }
    (lines, None)
}

fn reference_line(painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    painter.line_segment([a, b], stroke);
    let dir = (b - a).normalized();
    if dir.length() > 0.5 {
        let normal = egui::vec2(-dir.y, dir.x);
        let tip = a + (b - a) * 0.5;
        painter.line_segment([tip, tip - dir * 8.0 + normal * 4.0], stroke);
        painter.line_segment([tip, tip - dir * 8.0 - normal * 4.0], stroke);
    }
}

/// Draws the plan with its stamps and texts, the highlights of the hovered
/// and selected elements and the handles of the selected ones; returns the
/// quads of the selected texts (ANN-007) and the handles (ELM-013).
fn draw_plan(
    painter: &egui::Painter,
    rect: Rect,
    camera: &Camera2d,
    plan: &PlanDrawing,
    (stamps, texts): (&LaidOutTexts, &LaidOutTexts),
    ws: &Workspace,
    palette: &Palette,
) -> (Vec<[Pos2; 4]>, Vec<Handle>) {
    let project = &ws.doc.project;
    // Spaces below the construction elements: a light tint and a thin
    // boundary (SPC-001).
    for stamp in &plan.stamps {
        painter.add(fill_shape(&stamp.fill, palette.space_tint, |p| {
            camera.to_screen(rect, p)
        }));
        for ring in &stamp.boundary {
            let points: Vec<Pos2> = ring.iter().map(|p| camera.to_screen(rect, *p)).collect();
            painter.add(Shape::closed_line(points, Stroke::new(SPACE_WIDTH, palette.projected)));
        }
    }
    // Overhead (dashed) and projected lines first, cut on top.
    for element in &plan.elements {
        for [a, b] in &element.overhead {
            let points = [camera.to_screen(rect, *a), camera.to_screen(rect, *b)];
            painter.extend(Shape::dashed_line(
                &points,
                Stroke::new(PROJECTED_WIDTH, palette.overhead),
                6.0,
                4.0,
            ));
        }
        for [a, b] in &element.projected {
            painter.line_segment(
                [camera.to_screen(rect, *a), camera.to_screen(rect, *b)],
                Stroke::new(PROJECTED_WIDTH, palette.projected),
            );
        }
    }
    for region in &plan.cut_regions {
        let fill = project
            .material(region.material)
            .map_or(Color32::from_gray(200), |m| rgb(m.cut_fill.foreground));
        painter.add(fill_shape(&region.fill, fill, |p| camera.to_screen(rect, p)));
        for polygon in &region.polygons {
            for ring in polygon_rings(polygon) {
                let points: Vec<Pos2> = ring.iter().map(|p| camera.to_screen(rect, *p)).collect();
                painter.add(Shape::closed_line(points, Stroke::new(CUT_WIDTH, palette.cut)));
            }
        }
    }
    // The stamps over the plan's lines (SPC-001).
    for (_, text) in stamps {
        paint(painter, text, palette.cut);
    }
    // The texts over the stamps (ANN-007).
    for (_, text) in texts {
        paint(painter, text, palette.text);
    }
    // A selected element this view's filter hides stays selected for the
    // other views but is not highlighted here (SEL-007).
    let shown = |id: ElementId| {
        plan.storey.is_none_or(|storey| {
            project
                .element(id)
                .is_some_and(|e| ws.is_selectable(e, Pane::Plan(storey)))
        })
    };
    for element in &plan.elements {
        let selected = ws.selection.contains_element(element.id) && shown(element.id);
        if let Some([a, b]) = element.reference_line
            && (selected || ws.prefs.show_reference_lines)
        {
            let color = if selected { palette.selection } else { palette.reference };
            reference_line(painter, camera.to_screen(rect, a), camera.to_screen(rect, b), color);
        }
    }
    if let Some(id) = ws.hover.filter(|id| !ws.selection.contains_element(*id)) {
        element_outline(
            painter,
            rect,
            camera,
            plan,
            texts,
            id,
            Stroke::new(HIGHLIGHT_WIDTH, palette.hover),
        );
    }
    let mut selected_texts = Vec::new();
    let selected: Vec<ElementId> = ws.selection.elements().into_iter().filter(|id| shown(*id)).collect();
    for &id in &selected {
        selected_texts.extend(element_outline(
            painter,
            rect,
            camera,
            plan,
            texts,
            id,
            Stroke::new(HIGHLIGHT_WIDTH, palette.selection),
        ));
    }
    // The handles over the selection's outlines, for the elements this plan
    // draws (ELM-013, SEL-008, EDT-009): nodes, edge midpoints, wall ends,
    // faces and reference lines.
    let handles = selection_handles(project, selected.into_iter().filter(|id| plan.element(*id).is_some()));
    for handle in &handles {
        painter.extend(handle_shapes(
            camera.to_screen(rect, handle.at),
            handle.style,
            palette.selection,
        ));
    }
    // The user origin next to the project origin (INP-014).
    if ws.frames.user_origin.is_placed() {
        draw_user_origin(painter, rect, camera, ws.frames.user_origin);
    }
    (selected_texts, handles)
}

/// The glyph of a snap of kind `snap` at its point `p` (INP-008, INP-024):
/// each kind has its own, and a free point shows the crosshair. Node and
/// intersection keep the square and the cross.
pub fn snap_glyph(p: Pos2, snap: SnapKind, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.5, color);
    let seg = |a: (f32, f32), b: (f32, f32)| {
        Shape::line_segment([p + egui::vec2(a.0, a.1), p + egui::vec2(b.0, b.1)], stroke)
    };
    let ring = |r: f32| Shape::circle_stroke(p, r, stroke);
    let poly = |pts: &[(f32, f32)]| pts.iter().map(|&(x, y)| p + egui::vec2(x, y)).collect::<Vec<_>>();
    let cross = |h: f32| vec![seg((-h, -h), (h, h)), seg((-h, h), (h, -h))];
    let plus = |h: f32| vec![seg((-h, 0.0), (h, 0.0)), seg((0.0, -h), (0.0, h))];
    match snap {
        SnapKind::Node => vec![Shape::rect_stroke(
            Rect::from_center_size(p, egui::vec2(10.0, 10.0)),
            0.0,
            stroke,
            StrokeKind::Middle,
        )],
        SnapKind::Handle => vec![Shape::rect_filled(
            Rect::from_center_size(p, egui::vec2(8.0, 8.0)),
            0.0,
            color,
        )],
        SnapKind::Centre => [vec![ring(6.0)], plus(3.0)].concat(),
        SnapKind::AxisPoint => vec![Shape::closed_line(
            poly(&[(0.0, -7.0), (7.0, 0.0), (0.0, 7.0), (-7.0, 0.0)]),
            stroke,
        )],
        SnapKind::Centroid => vec![ring(6.0), Shape::circle_filled(p, 2.0, color)],
        SnapKind::Intersection => cross(6.0),
        SnapKind::Midpoint => vec![Shape::closed_line(
            poly(&[(0.0, -7.0), (6.0, 5.0), (-6.0, 5.0)]),
            stroke,
        )],
        SnapKind::Division => vec![Shape::closed_line(
            poly(&[(0.0, 7.0), (6.0, -5.0), (-6.0, -5.0)]),
            stroke,
        )],
        SnapKind::GuideIntersection => [cross(6.0), vec![ring(3.0)]].concat(),
        SnapKind::Perpendicular => vec![seg((-6.0, 6.0), (6.0, 6.0)), seg((0.0, 6.0), (0.0, -6.0))],
        SnapKind::Tangent => vec![ring(5.0), seg((-7.0, -5.0), (7.0, -5.0))],
        SnapKind::Edge => vec![ring(5.0)],
        SnapKind::Guide => vec![seg((-7.0, 0.0), (7.0, 0.0)), Shape::circle_filled(p, 2.5, color)],
        SnapKind::Grid => plus(5.0),
        SnapKind::Constrained => vec![Shape::convex_polygon(
            poly(&[(0.0, -4.0), (4.0, 0.0), (0.0, 4.0), (-4.0, 0.0)]),
            color,
            Stroke::NONE,
        )],
        SnapKind::Typed => vec![Shape::circle_filled(p, 2.5, color)],
        SnapKind::Free => crosshair(p, color),
    }
}

/// The pointer of a parameter transfer mode (ELM-003): the eyedropper
/// picks, the syringe copies settings into elements. Neither is the
/// crosshair the drawing tools show, so a held gesture changes the pointer
/// with any tool.
pub fn transfer_cursor(mode: TransferMode) -> CursorIcon {
    match mode {
        TransferMode::PickUp => CursorIcon::PointingHand,
        TransferMode::Inject => CursorIcon::Copy,
    }
}

/// The glyph beside the pointer `p` in a parameter transfer mode (ELM-003):
/// an eyedropper for pick-up and a syringe for inject, both pointing at the
/// pointer from the upper right.
pub fn transfer_glyph(p: Pos2, mode: TransferMode, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.5, color);
    // Along the tool from its tip near the pointer to its far end.
    let along = egui::vec2(1.0, -1.0).normalized();
    let across = egui::vec2(-along.y, along.x);
    let tip = p + egui::vec2(8.0, -8.0);
    let at = |t: f32, s: f32| tip + along * t + across * s;
    match mode {
        TransferMode::PickUp => vec![
            // The glass tube and the rubber bulb.
            Shape::line_segment([at(0.0, 0.0), at(3.0, 0.0)], stroke),
            Shape::closed_line(vec![at(3.0, -1.8), at(10.0, -1.8), at(10.0, 1.8), at(3.0, 1.8)], stroke),
            Shape::circle_filled(at(13.0, 0.0), 3.0, color),
        ],
        TransferMode::Inject => vec![
            // The needle, the barrel, the plunger and its handle.
            Shape::line_segment([at(0.0, 0.0), at(4.0, 0.0)], stroke),
            Shape::closed_line(vec![at(4.0, -2.2), at(12.0, -2.2), at(12.0, 2.2), at(4.0, 2.2)], stroke),
            Shape::line_segment([at(12.0, 0.0), at(16.0, 0.0)], stroke),
            Shape::line_segment([at(16.0, -2.8), at(16.0, 2.8)], stroke),
        ],
    }
}

/// The tooltip of a parameter transfer's [`Preview`](transfer::Preview)
/// beside the pointer, before the click (ELM-003, EDT-020): what the click
/// does, the settings that would transfer and those that would be skipped,
/// with the reasons. Plan and 3D views show it alike.
pub fn transfer_tooltip(response: &Response, preview: &transfer::Preview) {
    response.clone().on_hover_ui_at_pointer(|ui| {
        ui.set_max_width(ui.spacing().tooltip_width);
        ui.strong(&preview.title);
        if let Some(reason) = &preview.refused {
            ui.colored_label(ui.visuals().warn_fg_color, reason);
            return;
        }
        if preview.applied.is_empty() {
            ui.label(tr!("view-transfer-preview-nothing"));
        } else {
            ui.label(tr!(
                "view-transfer-preview-applied",
                fields = preview.applied.join(", ")
            ));
        }
        if !preview.skipped.is_empty() {
            ui.label(tr!(
                "view-transfer-preview-skipped",
                fields = preview.skipped.join(", ")
            ));
        }
    });
}

/// The ticks of the hovered edge's division points (INP-010): a short
/// stroke across the divided stretch at each point, 4 points to either
/// side, `to_screen` mapping model to screen positions.
pub fn division_ticks(hovered: &Hovered, to_screen: impl Fn(DVec2) -> Pos2, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.0, color);
    (hovered.points.iter())
        .map(|&q| {
            let p = to_screen(q);
            let along = (to_screen(q + hovered.span.direction_at(q)) - p).normalized();
            let across = egui::vec2(-along.y, along.x) * 4.0;
            Shape::line_segment([p - across, p + across], stroke)
        })
        .collect()
}

/// A guide drawn dashed (INP-006, INP-007): its part inside the model
/// rectangle from `min` to `max`, `to_screen` mapping model to screen
/// positions; circles and arcs in pieces within half a pixel of the curve.
pub fn guide_dashes(
    shape: &GuideShape,
    min: DVec2,
    max: DVec2,
    to_screen: impl Fn(DVec2) -> Pos2,
    color: Color32,
) -> Vec<Shape> {
    let pixels_per_metre = f64::from((to_screen(min + DVec2::X) - to_screen(min)).length());
    (shape.clip(min, max, 0.5 / pixels_per_metre).into_iter())
        .flat_map(|polyline| {
            let points: Vec<Pos2> = polyline.into_iter().map(&to_screen).collect();
            Shape::dashed_line(&points, Stroke::new(1.0, color), 6.0, 4.0)
        })
        .collect()
}

/// The crosshair of a free point (INP-008): four arms around a gap.
pub fn crosshair(p: Pos2, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.0, color);
    [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
        .into_iter()
        .map(|(x, y)| {
            let d = egui::vec2(x, y);
            Shape::line_segment([p + d * 3.0, p + d * 10.0], stroke)
        })
        .collect()
}

/// The overlay of a command state beside the snap glyph at `p`, above and
/// to the left of it (INP-008); none for [`CursorState::Normal`].
pub fn cursor_state_glyph(p: Pos2, state: CursorState, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.5, color);
    let q = p + egui::vec2(-14.0, -14.0);
    let seg = |a: (f32, f32), b: (f32, f32)| {
        Shape::line_segment([q + egui::vec2(a.0, a.1), q + egui::vec2(b.0, b.1)], stroke)
    };
    let plus = |x: f32| vec![seg((x - 3.0, 0.0), (x + 3.0, 0.0)), seg((x, -3.0), (x, 3.0))];
    match state {
        CursorState::Normal => Vec::new(),
        CursorState::Copy => plus(0.0),
        CursorState::MultipleCopy => [plus(-5.0), plus(5.0)].concat(),
        CursorState::TrimTarget => vec![
            Shape::circle_stroke(q + egui::vec2(-3.0, 4.0), 2.0, stroke),
            Shape::circle_stroke(q + egui::vec2(3.0, 4.0), 2.0, stroke),
            seg((-2.0, 2.0), (4.0, -5.0)),
            seg((2.0, 2.0), (-4.0, -5.0)),
        ],
        CursorState::ChooseSide => vec![
            seg((-6.0, 0.0), (6.0, 0.0)),
            seg((-6.0, 0.0), (-3.0, -3.0)),
            seg((-6.0, 0.0), (-3.0, 3.0)),
            seg((6.0, 0.0), (3.0, -3.0)),
            seg((6.0, 0.0), (3.0, 3.0)),
        ],
    }
}

/// The label beside the cursor: the tracker, then the name of the snap kind
/// (INP-002, INP-008); empty for a free point without a tracker.
pub fn cursor_label(tracker: Option<String>, snap: SnapKind) -> String {
    let mut label = tracker.unwrap_or_default();
    if let Some(key) = snap.label_key() {
        if !label.is_empty() {
            label.push('\n');
        }
        label.push_str(&crate::tr!(key));
    }
    label
}

/// Shows the plan of `storey` and handles its input.
pub fn ui(ui: &mut Ui, ws: &mut Workspace, storey: StoreyId) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let mut state = ws.plan_views.remove(&storey).unwrap_or_default();
    state.last_rect = rect;
    let plan = ws.doc.plan(storey);
    if !state.fitted && rect.width() > 10.0 {
        state.fit(rect, &plan);
        state.zoom_history = ZoomHistory::default();
        state.fitted = true;
    }
    let pane = Pane::Plan(storey);
    if response.hovered() && ui.input(|i| i.pointer.any_pressed()) {
        ws.active_pane = Some(pane);
        ws.active_storey = storey;
        response.request_focus();
    }
    // Keep Tab, arrows and Esc in the view while it has focus: they belong to
    // point input (INP-003), not to focus navigation.
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }
    let active = ws.active_pane == Some(pane);
    let now = ui.input(|i| i.time);

    // Navigation (VIEW-014, HW-002).
    if response.hovered() {
        let events = ui.input(|i| i.raw.events.clone());
        let pointer = response.hover_pos().unwrap_or(rect.center());
        for event in events {
            match event {
                Event::MouseWheel {
                    unit, delta, modifiers, ..
                } => {
                    state.record(now);
                    if unit == egui::MouseWheelUnit::Point && !modifiers.command && !modifiers.ctrl {
                        state.camera.pan(delta);
                    } else {
                        let notches = if unit == egui::MouseWheelUnit::Point {
                            delta.y / 50.0
                        } else {
                            delta.y
                        };
                        state.camera.zoom_at(rect, pointer, 1.2f64.powf(f64::from(notches)));
                    }
                }
                Event::Zoom(factor) => {
                    state.record(now);
                    state.camera.zoom_at(rect, pointer, f64::from(factor));
                }
                _ => {}
            }
        }
    }
    if response.drag_started_by(PointerButton::Middle) {
        state.zoom_history.record(state.camera);
    }
    if response.dragged_by(PointerButton::Middle) {
        state.camera.pan(response.drag_delta());
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }

    let camera = state.camera;
    state.stamps = layout_stamps(
        ui.ctx(),
        &plan,
        &state,
        &ws.doc.project.settings.units,
        &ws.prefs.number_format(),
    );
    let editing = ws.tool.editor.as_ref().map(TextEditor::element);
    state.texts = layout_texts(ui.ctx(), &ws.doc.project, storey, &state, editing);
    let palette = Palette::new(ui.visuals());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, palette.paper);
    draw_grid(&painter, rect, &camera, &palette);

    let elevation = ws.doc.project.storeys.get(storey).map_or(0.0, |s| s.elevation);
    let surface = PlanSurface {
        camera,
        rect,
        elevation,
    };
    let pointer = response.hover_pos();
    let cursor_world = pointer.and_then(|p| surface.to_plane(screen(p)));
    // Lines hit within the pick tolerance, nodes within the snap radius
    // (SEL-002, Appendix D.1).
    let tolerance = PickTolerance {
        line: PICK_TOLERANCE_PX / camera.scale,
        node: f64::from(ws.prefs.snap_radius) / camera.scale,
    };
    let pick_tolerance = tolerance.line;
    let pick_mode = ws.prefs.pick_mode();
    let drawing_tool = ws.takes_points();
    let mods = ui.input(|i| modifiers(i.modifiers));
    // Parameter transfer (ELM-003): while its gesture is held or its mode
    // latched, a click picks up or injects instead of selecting or placing a
    // point; the tool keeps its input. Contour detection keeps Alt for its
    // edge-only pick (INP-018), and an open text editor its clicks.
    let transfer = ws
        .transfer
        .mode(mods, &ws.keymap, transfer::gestures_free(&ws.tool))
        .filter(|_| ws.tool.editor.is_none() && ws.active_consumer == Consumer::Tool);
    let selecting = transfer.is_none() && (!drawing_tool || mods.command);
    // The selection region tool owns the clicks: its area input draws the
    // region instead of selecting, and nothing is picked (SEL-005).
    let region_tool = selecting && ws.tool.kind == ToolKind::Region && ws.active_consumer == Consumer::Tool;
    // Only the view under the cursor or taking the keys needs snap targets.
    state.cursor = cursor_world;
    let input = (drawing_tool && (cursor_world.is_some() || active)).then(|| {
        let click_distance = ui.ctx().options(|o| o.input_options.max_click_dist);
        PlanInput::new(ws, storey, &surface, click_distance)
    });

    // An area selection of another shape than the Select tool's ends, as
    // does one waiting for clicks once the view no longer selects (SEL-003).
    if state
        .area
        .as_ref()
        .is_some_and(|area| area.kind() != ws.prefs.area_shape || (!selecting && !area.dragging()))
    {
        state.area = None;
    }
    // Clicks go to an area selection that waits for them (SEL-003).
    let area_clicks = state.area.as_ref().is_some_and(|area| !area.dragging());

    // Hover: preselection for the selection tool (SEL-001), and the place
    // of the highlighted candidate among several, counted from one.
    let mut hover_place = None;
    if let Some(world) = cursor_world {
        if transfer.is_some() || (selecting && !region_tool && !ws.tool.is_drawing() && !area_clicks) {
            let candidates = pick(
                ws,
                &plan,
                (&state.stamps, &state.texts),
                (world, camera.to_screen(rect, world)),
                tolerance,
                pick_mode,
            );
            let index = match state.pick {
                Some((p, i)) if p.distance(world) <= pick_tolerance => i,
                _ => 0,
            };
            let count = candidates.len();
            ws.hover = candidates.get(index % count.max(1)).copied();
            hover_place = (count > 1).then(|| (index % count + 1, count));
        } else {
            ws.hover = None;
        }
    } else if response.hovered() || !ui.ui_contains_pointer() {
        ws.hover = None;
    }

    // The edit palette of a handle (EDT-008) takes its keys before the
    // view: Esc closes it rather than clearing the selection.
    edit_palette::close_if_stale(ws);
    ws.end_stale_reshape();
    let mut edit_command = None;
    if active && !ui.ctx().text_edit_focused() {
        edit_command = edit_palette::keys(ui, ws, storey);
        handle_keys(ui, ws, &mut state, input.as_ref(), cursor_world);
    }
    // Contour detection (INP-018) picks from the cached graph of the plan
    // under the cursor; the app ends held detection when its key is released.
    // The space tool picks rooms from the storey's wall footprints at the
    // cursor as it is, never snapped onto a wall face (SPC-001).
    if ws.active_consumer == Consumer::Tool
        && ws.tool.detecting()
        && let Some(cursor) = cursor_world
        && let Some(input) = &input
    {
        if ws.tool.kind == ToolKind::Space {
            let regions = ws.doc.space_regions(storey);
            ws.tool.space.set_source(regions, cursor);
        } else {
            let graph = ws.doc.contour_graph(storey);
            ws.tool.detection.set_source(storey, graph, input.radius);
            ws.tool.detection.edge_only = mods.alt;
        }
    }

    // ANN-007: a press in the view, outside the open text editor, commits
    // it; neither the press nor its click or drag does anything else.
    if ws.tool.editor.is_some() && response.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
        ws.commit_text_editor();
        state.editor_press = true;
    }
    // With the Text tool, a click on a text edits it rather than placing a
    // new one (ANN-007).
    if ws.tool.kind == ToolKind::Text
        && transfer.is_none()
        && ws.active_consumer == Consumer::Tool
        && ws.tool.editor.is_none()
        && !state.editor_press
        && response.clicked_by(PointerButton::Primary)
        && let Some(pos) = pointer
        && let Some((id, _)) = state.texts.iter().rev().find(|(_, text)| text.hit(pos))
    {
        ws.edit_text(*id);
        state.editor_press = true;
    }
    let swallowed = state.editor_press;
    if !ui.input(|i| i.pointer.primary_down()) {
        state.editor_press = false;
    }
    // A press in the view closes the edit palette; a click on a handle of
    // the selection opens the palette of its part instead of picking, unless
    // Shift or Cmd adds to the selection or selects while drawing (EDT-008).
    if response.clicked_by(PointerButton::Primary) || response.drag_started_by(PointerButton::Primary) {
        ws.reshape.palette = None;
    }
    let clicked_handle = cursor_world
        .filter(|_| {
            response.clicked_by(PointerButton::Primary)
                && selecting
                && !region_tool
                && !swallowed
                && !area_clicks
                && !mods.shift
                && !mods.command
        })
        .and_then(|world| handles::hit(&state.last_handles, world, tolerance.node).copied());
    // EDT-009: a press-drag on a handle of the selection runs the part's
    // drag command, which starts the reshape tool at the handle, instead of
    // an area selection; the release places the part.
    let pressed_handle = ui
        .input(|i| i.pointer.press_origin())
        .and_then(|p| surface.to_plane(screen(p)))
        .filter(|_| {
            response.drag_started_by(PointerButton::Primary)
                && selecting
                && !region_tool
                && !swallowed
                && !area_clicks
                && !mods.shift
                && !mods.command
                && !mods.alt
        })
        .and_then(|world| handles::hit(&state.last_handles, world, tolerance.node).copied());
    if let Some(handle) = pressed_handle {
        state.handle_drag = edit_palette::drag(ws, storey, handle);
    }
    // Where the area selection takes a click (SEL-003): while it waits for
    // clicks, or, with the polygon, on empty space, which starts it, so that
    // clicks on elements still select them.
    let area_click = cursor_world.filter(|_| {
        response.clicked_by(PointerButton::Primary)
            && selecting
            && !swallowed
            && clicked_handle.is_none()
            && (area_clicks
                || (state.area.is_none() && ws.prefs.area_shape == AreaShape::Polygon && ws.hover.is_none()))
    });

    // Clicks of the selection tool; a double-click on a text opens its
    // editor (ANN-007).
    let clicked = response.clicked_by(PointerButton::Primary);
    if clicked
        && let Some(mode) = transfer
        && !swallowed
        && cursor_world.is_some()
    {
        // The candidate the hover highlights, Tab cycling included. The
        // second click of a double-click transfers nothing, so the first
        // one's status line stays (ELM-003).
        if !response.double_clicked_by(PointerButton::Primary) {
            transfer::click(ws, mode, ws.hover);
        }
        state.last_hit = None;
    } else if let Some(handle) = clicked_handle {
        ws.reshape.palette = EditPalette::open(ws, storey, handle);
        state.last_hit = None;
    } else if clicked
        && selecting
        && !region_tool
        && !swallowed
        && area_click.is_none()
        && let Some(world) = cursor_world
    {
        let shift = ui.input(|i| i.modifiers.shift);
        let candidates = pick(
            ws,
            &plan,
            (&state.stamps, &state.texts),
            (world, camera.to_screen(rect, world)),
            tolerance,
            pick_mode,
        );
        let index = match state.pick {
            Some((p, i)) if p.distance(world) <= pick_tolerance => i,
            _ => 0,
        };
        state.pick = Some((world, index));
        // A grouped element selects its group; Shift toggles it whole
        // (ELM-015). The second click of a double-click acts on what the
        // first selected.
        let double = response.double_clicked_by(PointerButton::Primary);
        let hit = match (double, state.last_hit) {
            (true, Some(first)) => Some(first),
            _ => {
                let hit = candidates.get(index % candidates.len().max(1)).copied();
                ws.click_select(pane, hit, shift);
                hit
            }
        };
        state.last_hit = hit;
        if double
            && let Some(id) = hit
            && ws.doc.project.element(id).is_some_and(|e| e.as_text().is_some())
        {
            ws.edit_text(id);
        }
    } else if clicked {
        // A click the selection tool did not take, such as one that
        // committed the open text editor, selected nothing: the second click
        // of a double-click acts on what it hits itself.
        state.last_hit = None;
    }
    // Points from the primary button in the chosen input mode (INP-020): a
    // press that becomes a drag takes its point where the button went down.
    if !selecting
        && transfer.is_none()
        && !swallowed
        && let Some(input) = &input
    {
        let at = |p: Option<Pos2>| p.and_then(|p| surface.to_plane(screen(p)));
        let (press_origin, latest) = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
        // The second click of a double-click is a click too, and so is the
        // third of a triple-click; a pick (INP-018) takes only the first, a
        // point step ignores the repeated point itself.
        let picking = ws.consumer().step().is_some_and(|s| s.expects == Expect::Pick);
        let repeated = picking
            && (response.double_clicked_by(PointerButton::Primary)
                || response.triple_clicked_by(PointerButton::Primary));
        let events = [
            (
                response.drag_started_by(PointerButton::Primary),
                PointerEvent::Pressed,
                at(press_origin),
            ),
            (
                response.clicked_by(PointerButton::Primary) && !repeated,
                PointerEvent::Clicked,
                cursor_world,
            ),
            (
                response.drag_stopped_by(PointerButton::Primary),
                PointerEvent::Released,
                at(latest).or(cursor_world),
            ),
            // A double-click needs no position.
            (
                response.double_clicked_by(PointerButton::Primary),
                PointerEvent::DoubleClicked,
                Some(cursor_world.unwrap_or_default()),
            ),
        ];
        for (_, event, world) in events.into_iter().filter(|(happened, ..)| *happened) {
            let Some(world) = world else { continue };
            let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
            let consumer = ws.active_consumer.get_mut(&mut ws.tool);
            let effect = ws
                .input
                .pointer(event, ws.prefs.input_mode, world, mods, consumer, &ctx);
            apply(ws, effect);
        }
    }
    // The release of a handle's drag places the part where the button went
    // up, whatever the input mode (EDT-009); typed input that already
    // placed it ended the tool.
    if state.handle_drag && !ui.input(|i| i.pointer.primary_down()) {
        state.handle_drag = false;
        let released = ui
            .input(|i| i.pointer.latest_pos())
            .and_then(|p| surface.to_plane(screen(p)))
            .or(cursor_world);
        if matches!(ws.active_consumer, Consumer::Reshape(_))
            && let Some(world) = released
            && let Some(input) = &input
        {
            let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
            let consumer = ws.active_consumer.get_mut(&mut ws.tool);
            let effect = ws.input.click(world, mods, consumer, &ctx);
            apply(ws, effect);
        }
    }

    // Point input: the resolved point and its tracker after this frame's
    // keys and clicks (INP-001, INP-002).
    let resolved: Option<(Resolved, Option<String>)> = cursor_world
        .filter(|_| !selecting && transfer.is_none())
        .zip(input.as_ref())
        .map(|(world, input)| {
            let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
            let resolved = ws.input.resolve(world, mods, &ctx);
            let tracker = ws.input.tracker(resolved.point, &ctx);
            (resolved, tracker)
        });
    state.tracker = resolved.as_ref().and_then(|(_, tracker)| tracker.clone());
    state.glyph = None;
    state.label = None;
    state.ticks.clear();
    state.preview.clear();
    state.pending.clear();
    state.guides.clear();

    // Area selection (SEL-003) by the Select tool's shape and mode: a
    // rectangle by a drag, a rotated rectangle by a drag of its base edge
    // and a click for its width, a polygon by clicks, or a drag for its
    // first edge, closed with Enter or a double-click (local_command cancels
    // any with Esc). A drag from the press that committed the open text
    // editor starts none (ANN-007).
    let world_at = |p: Pos2| camera.to_world(rect, p);
    // SEL-005: an Alt-drag of the selection region's outline with the
    // region tool moves the region, not the model.
    let latest = response.interact_pointer_pos().or(pointer).map(world_at);
    if region_tool && mods.alt && response.drag_started_by(PointerButton::Primary) {
        let start = ui.input(|i| i.pointer.press_origin()).map(world_at);
        let reach = tolerance.line.max(tolerance.node);
        state.region_drag = start.filter(|p| {
            ws.selection_region
                .as_ref()
                .is_some_and(|region| region.shows_on(storey) && region.outline_hit(*p, reach))
        });
    }
    if let Some(start) = state.region_drag {
        if response.drag_stopped_by(PointerButton::Primary) {
            if let (Some(end), Some(region)) = (latest, &mut ws.selection_region) {
                region.translate(end - start);
            }
            state.region_drag = None;
        } else if !response.dragged_by(PointerButton::Primary) {
            state.region_drag = None;
        }
    }
    let region_dragging = state.region_drag.is_some() || (region_tool && mods.alt);
    if selecting
        && !swallowed
        && !region_dragging
        && pressed_handle.is_none()
        && state.area.is_none()
        && response.drag_started_by(PointerButton::Primary)
    {
        let start = ui.input(|i| i.pointer.press_origin()).map(world_at);
        state.area = start.map(|start| AreaInput::drag(ws.prefs.area_shape, start));
    }
    let finish = std::mem::take(&mut state.finish_area);
    let step = match (state.area.take(), area_click) {
        // A base edge shorter than a click's tolerance is no edge.
        (Some(area), _) if response.drag_stopped_by(PointerButton::Primary) => {
            latest.map_or(AreaStep::Cancelled, |end| {
                let min_length = f64::from(ui.ctx().options(|o| o.input_options.max_click_dist)) / camera.scale;
                area.released(end, min_length)
            })
        }
        (Some(area), Some(_)) if response.double_clicked_by(PointerButton::Primary) => area.close(),
        (Some(area), Some(p)) => area.clicked(p),
        (Some(area), None) if finish => area.close(),
        (Some(area), None) if area.dragging() && !response.dragged_by(PointerButton::Primary) => AreaStep::Cancelled,
        (Some(area), None) => AreaStep::Open(area),
        (None, Some(p)) => AreaStep::Open(AreaInput::Polygon { corners: vec![p] }),
        (None, None) => AreaStep::Cancelled,
    };
    match step {
        AreaStep::Open(area) => state.area = Some(area),
        AreaStep::Cancelled => {}
        // SEL-005: the region tool's shape becomes the selection region, on
        // this storey and covering the storeys of the tool's option; the
        // selection stays.
        AreaStep::Select { shape, .. } if region_tool => {
            ws.selection_region = Some(SelectionRegion {
                shape,
                storey,
                storeys: ws.prefs.region_storeys,
            });
        }
        AreaStep::Select { shape, left_to_right } => {
            let fully = ws.prefs.area_mode.fully(left_to_right);
            let on_screen = shape_on_screen(&shape, |p| camera.to_screen(rect, p));
            let shift = ui.input(|i| i.modifiers.shift);
            let world = SelectionArea::new(&shape, fully);
            let mut caught = plan.in_shape(&world);
            caught.extend(texts_in_shape(
                &ws.doc.project,
                storey,
                &state.texts,
                &SelectionArea::new(&on_screen, fully),
                &world,
            ));
            ws.select_area(pane, &caught, shift);
        }
    }

    // Drawing.
    (state.selected_texts, state.last_handles) = draw_plan(
        &painter,
        rect,
        &camera,
        &plan,
        (&state.stamps, &state.texts),
        ws,
        &palette,
    );
    // The handle under the cursor while the view selects, within the snap
    // radius (EDT-008, Appendix D.1), ringed in the hover colour.
    state.hovered_handle = cursor_world
        .filter(|_| selecting && !region_tool && !area_clicks && !response.dragged())
        .and_then(|world| handles::hit(&state.last_handles, world, tolerance.node).copied());
    if let Some(handle) = &state.hovered_handle {
        painter.extend(hover_shapes(camera.to_screen(rect, handle.at), palette.hover));
    }
    // The edit palette beside its handle (EDT-008); a command run from it
    // gives the keys back to the view (INP-003).
    if let Some(open) = ws.reshape.palette.as_ref().filter(|p| p.storey == storey) {
        let anchor = camera.to_screen(rect, open.handle.at);
        edit_command = edit_palette::show(ui, open, anchor).or(edit_command);
    }
    if let Some(command) = edit_command {
        edit_palette::run(ws, command);
        response.request_focus();
    }
    state.measure = draw_measurement(&painter, rect, &camera, ws, storey, &palette);
    let dragged_by = state
        .region_drag
        .zip(latest)
        .map_or(DVec2::ZERO, |(start, end)| end - start);
    state.region_marked = draw_region(
        &painter,
        (rect, &camera),
        &plan,
        &state.texts,
        ws,
        (storey, dragged_by),
        &palette,
    );
    if let Some(mode) = transfer
        && let Some(p) = pointer
    {
        ui.ctx().set_cursor_icon(transfer_cursor(mode));
        painter.extend(transfer_glyph(p, mode, palette.selection));
        // The hover highlights the candidate; the tooltip previews it.
        if let Some(preview) = ws.hover.and_then(|id| transfer::preview(ws, mode, id)) {
            transfer_tooltip(&response, &preview);
        }
    }
    // The area selection's outline: solid when it takes what lies fully
    // inside, dashed when it takes what lies partially inside (SEL-003).
    if let Some(area) = &state.area
        && let Some(p) = latest
    {
        let fully = ws.prefs.area_mode.fully(area.left_to_right(p));
        let (outline, closed) = area.outline(p);
        let points: Vec<Pos2> = outline.iter().map(|q| camera.to_screen(rect, *q)).collect();
        let tinted = !matches!(area, AreaInput::Polygon { .. });
        draw_area(&painter, &points, (closed, tinted), fully, palette.selection);
    }
    if let (Some((resolved, tracker)), Some(p)) = (resolved, pointer) {
        let target = camera.to_screen(rect, resolved.point);
        let mut preview = ws.consumer().preview(&ws.doc.project, &resolved);
        // Input that started on another storey is previewed only in that
        // storey's plan (UND-003).
        if !on_storey(ws.active_consumer.storey(&ws.tool), storey) {
            preview.outlines.clear();
        }
        for (ring, closed) in &preview.outlines {
            let points: Vec<Pos2> = ring.iter().map(|q| camera.to_screen(rect, *q)).collect();
            let stroke = Stroke::new(1.5, palette.preview);
            if *closed {
                painter.add(Shape::closed_line(points, stroke));
            } else {
                painter.add(Shape::line(points, stroke));
            }
        }
        state.preview = preview.outlines;
        let pending = if ws.active_consumer == Consumer::Tool && on_storey(ws.tool.storey, storey) {
            &ws.tool.points[..]
        } else {
            &[]
        };
        for q in pending {
            painter.circle_filled(camera.to_screen(rect, *q), 3.0, palette.preview);
        }
        state.pending = pending.to_vec();
        let (a, b) = (
            camera.to_world(rect, rect.left_bottom()),
            camera.to_world(rect, rect.right_top()),
        );
        for guide in &resolved.guides {
            let to_screen = |q| camera.to_screen(rect, q);
            painter.extend(guide_dashes(&guide.shape, a.min(b), a.max(b), to_screen, palette.snap));
        }
        state.guides.clone_from(&resolved.guides);
        if let Some(hovered) = &resolved.hovered {
            painter.extend(division_ticks(hovered, |q| camera.to_screen(rect, q), palette.snap));
            state.ticks.clone_from(&hovered.points);
        }
        painter.extend(snap_glyph(target, resolved.snap.kind, palette.snap));
        painter.extend(cursor_state_glyph(target, preview.cursor, palette.snap));
        state.glyph = Some((resolved.snap.kind, preview.cursor));
        let label = cursor_label(tracker, resolved.snap.kind);
        state.label = Some(label.clone());
        if !label.is_empty() {
            let galley_pos = p + egui::vec2(16.0, 14.0);
            let font = FontId::monospace(12.0);
            let rect_text = painter.text(galley_pos, Align2::LEFT_TOP, &label, font.clone(), Color32::TRANSPARENT);
            painter.rect_filled(
                rect_text.expand(3.0),
                3.0,
                ui.visuals().extreme_bg_color.gamma_multiply(0.92),
            );
            painter.text(galley_pos, Align2::LEFT_TOP, label, font, ui.visuals().text_color());
        }
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        #[cfg(feature = "perf")]
        if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
            ws.perf.pointer_feedback();
        }
    }
    state.hover_label = None;
    if let (Some(id), Some(p)) = (ws.hover, pointer)
        && let Some(e) = ws.doc.project.element(id)
    {
        // The key is named only where it cycles the candidates: not while a
        // modifier is held, such as the one that selects with a creation
        // tool, nor while Tab belongs to point input.
        let cycles = mods == Modifiers::default() && local_commands(ws).contains(&view_keys::CYCLE_CANDIDATES);
        let next_key = ws
            .keymap
            .effective_bindings(view_keys::CYCLE_CANDIDATES)
            .first()
            .filter(|_| cycles)
            .map(|binding| ui.ctx().format_shortcut(&binding.shortcut()));
        let text = hover_label(&ws.doc.project, e, hover_place, next_key);
        // Above the cursor, growing upwards, clear of the tracker label
        // below it (INP-002).
        let galley = painter.layout_no_wrap(text.clone(), FontId::proportional(12.0), palette.hover);
        let at = Align2::LEFT_BOTTOM.anchor_size(p + egui::vec2(14.0, -14.0), galley.size());
        painter.rect_filled(at.expand(3.0), 3.0, ui.visuals().extreme_bg_color.gamma_multiply(0.92));
        painter.galley(at.min, galley, palette.hover);
        state.hover_label = Some(text);
    }

    response.context_menu(|ui| context_menu(ui, ws, pane));
    state.editor = text_editor(ui, ws, &state, storey);
    ws.plan_views.insert(storey, state);
}

/// The open text editor's font size on screen in points (ANN-007): the
/// text's drawn size, kept between these bounds so that it stays readable
/// and fits the view.
const EDITOR_MIN_PT: f32 = 9.0;
const EDITOR_MAX_PT: f32 = 72.0;

/// Shows the open inline text editor when its text lies on `storey`
/// (ANN-007): a multi-line field at the anchor, placed by the text's anchor
/// position, in the text's drawn size where practical. Plain Enter starts a
/// new line, Ctrl/Cmd+Enter and a loss of focus commit the content as one
/// undo step, Esc cancels. While the field has focus, typed keys stay text:
/// single-key shortcuts are off (UI-008) and the view's keys are not handled.
/// Returns the editor's screen rectangle and font size.
fn text_editor(ui: &Ui, ws: &mut Workspace, state: &PlanViewState, storey: StoreyId) -> Option<(Rect, f32)> {
    let editor = ws.tool.editor.as_ref().filter(|e| e.storey() == storey)?;
    let text = editor.text.as_text()?;
    let size_mm = ws
        .doc
        .project
        .text_style(text.style)
        .map_or(STAMP_SIZE_MM, |style| text.effective_size_mm(style));
    let size = (state.scale.paper_mm_to_model(size_mm) * state.camera.scale) as f32;
    let size = size.clamp(EDITOR_MIN_PT, EDITOR_MAX_PT);
    let align = |fraction: f64| match fraction {
        f if f < 0.25 => egui::Align::Min,
        f if f > 0.75 => egui::Align::Max,
        _ => egui::Align::Center,
    };
    let pivot = Align2([align(text.anchor_pos.x_fraction()), align(text.anchor_pos.y_fraction())]);
    let anchor = state.camera.to_screen(state.last_rect, text.anchor);
    // The field's own id for each opening: egui reports a lost focus for two
    // frames, and keeps the cursor and the field's undo per id, none of which
    // must reach the next editor. The area keeps one id, as egui never
    // forgets an area.
    let id = egui::Id::new("plan-text-editor").with(editor.opening);
    let font = FontId::proportional(size);
    let ctx = ui.ctx().clone();
    let focused = ctx.memory(|m| m.has_focus(id));
    // Taken before the field sees them: Ctrl/Cmd+Enter would start a line.
    let commit_key = focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
    let escape = focused && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
    let editor = ws.tool.editor.as_mut()?;
    let width = editor
        .content
        .split('\n')
        .map(|line| {
            ui.painter()
                .layout_no_wrap(line.to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0, f32::max)
        + size;
    let area = egui::Area::new(egui::Id::new("plan-text-editor-area"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .pivot(pivot)
        .constrain(false)
        .show(&ctx, |ui| {
            egui::TextEdit::multiline(&mut editor.content)
                .id(id)
                // Esc cancels the editor rather than only dropping its focus.
                .event_filter(egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    tab: false,
                })
                .font(font)
                .desired_rows(1)
                .desired_width(width.max(size * 4.0))
                .show(ui)
                .response
        });
    let response = area.inner;
    ctx.accesskit_node_builder(id, |node| node.set_label(crate::tr!("view-plan-text-editor")));
    // The focus waits for a frame without a click: the click that opened the
    // editor would take it away again, as a click elsewhere.
    if editor.wants_focus && !ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_released()) {
        editor.wants_focus = false;
        response.request_focus();
    }
    if escape || commit_key || response.lost_focus() {
        // The view takes the keys again.
        response.surrender_focus();
        if escape {
            ws.cancel_text_editor();
        } else {
            ws.commit_text_editor();
        }
        return None;
    }
    Some((area.response.rect, size))
}

/// Draws the lines and points of the measure tool's measurement picked on
/// `storey`, in progress or finished (MEA-001), and returns the lines.
fn draw_measurement(
    painter: &egui::Painter,
    rect: Rect,
    camera: &Camera2d,
    ws: &Workspace,
    storey: StoreyId,
    palette: &Palette,
) -> Vec<Vec<DVec2>> {
    let measure = &ws.tool.measure;
    if ws.tool.kind != ToolKind::Measure || measure.storey != Some(storey) {
        return Vec::new();
    }
    let lines = measure.lines();
    for line in &lines {
        let points: Vec<Pos2> = line.iter().map(|q| camera.to_screen(rect, *q)).collect();
        painter.add(Shape::line(points, Stroke::new(1.5, palette.preview)));
    }
    for q in measure.points() {
        painter.circle_filled(camera.to_screen(rect, *q), 3.0, palette.preview);
    }
    lines
}

/// Runs a command of the drawing tool. The spaces the space tool creates
/// become the selection, so that one click into a room shows its name and
/// area in the properties, ready to be edited (SPC-001, UI-002); the tool
/// stays active for the next room.
fn execute_tool_command(ws: &mut Workspace, command: Command) {
    let created: Vec<ElementId> = match &command {
        Command::AddElements(elements) if ws.tool.kind == ToolKind::Space => elements.iter().map(|e| e.id).collect(),
        _ => Vec::new(),
    };
    if ws.execute(command) && !created.is_empty() {
        ws.select_ids(&created);
    }
}

/// Runs what a key, click or double-click asks for. Esc that found nothing
/// to cancel goes on down the ladder: a transient consumer, the selection,
/// then the drawing tool (INP-003). A transient consumer that is done hands
/// over its result (INP-014); the reshape tool's command ends it (EDT-009).
fn apply(ws: &mut Workspace, effect: Effect) {
    match effect {
        Effect::NothingToCancel if ws.active_consumer != Consumer::Tool => ws.end_consumer(),
        Effect::None => {}
        Effect::Execute(command) if ws.active_consumer == Consumer::Tool => execute_tool_command(ws, command),
        Effect::Execute(command) if matches!(ws.active_consumer, Consumer::Reshape(_)) => ws.finish_reshape(command),
        Effect::Execute(command) => {
            ws.execute(command);
        }
        Effect::Error(message) => ws.error(message),
        Effect::NothingToCancel if !ws.selection.is_empty() => {
            ws.clear_selection();
        }
        Effect::NothingToCancel => ws.select_tool(ToolKind::Select),
    }
    ws.settle_consumer();
}

/// Translates the frame's key events into point input (INP-003) and runs
/// the plan's local commands (HW-003): first those invoked since the last
/// frame, then those whose keys the [keymap](crate::commands::Keymap)
/// matches among the ones active now ([`local_commands`]). Typed characters
/// stay text for point input.
fn handle_keys(
    ui: &Ui,
    ws: &mut Workspace,
    state: &mut PlanViewState,
    input: Option<&PlanInput>,
    cursor_world: Option<DVec2>,
) {
    for id in std::mem::take(&mut ws.view_commands) {
        local_command(ws, state, input, cursor_world, id);
    }
    let events = ui.input(|i| i.events.clone());
    for event in events {
        let key = match event {
            Event::Text(text) if !ui.input(|i| i.modifiers.command) => KeyInput::Text(text),
            // INP-004: provisional keys; Primary+Shift+P is the command palette.
            Event::Key {
                key: Key::P,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.command && ws.consumer().step().is_some() => {
                if modifiers.shift {
                    KeyInput::SwitchReference
                } else {
                    KeyInput::SwitchFields
                }
            }
            Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } => {
                // A held key repeats; detection switched off with Esc stays
                // off until the key is pressed again.
                if let Some(id) = ws.keymap.matching(&local_commands(ws), key, modifiers)
                    && !(repeat && id == view_keys::HOLD_CONTOUR_DETECTION)
                {
                    local_command(ws, state, input, cursor_world, id);
                }
                continue;
            }
            _ => continue,
        };
        send_key(ws, input, key);
    }
}

/// The local commands whose keys the plan view handles in the current state
/// (HW-003): the wall reference line while the wall tool waits for points
/// and nothing is typed (WAL-007); Tab for point input while it takes the
/// keys or cycles snap candidates, otherwise for the overlapping candidates
/// under the cursor (SEL-001); Backspace, Enter and Esc for point input;
/// the key held for contour detection while the wall, slab or space tool is
/// active and nothing is typed (INP-018).
fn local_commands(ws: &Workspace) -> Vec<CommandId> {
    let mut ids = Vec::new();
    let tool = ws.active_consumer == Consumer::Tool && ws.input.typed.is_empty();
    if tool && ws.tool.kind == ToolKind::Wall {
        ids.push(view_keys::CYCLE_REFERENCE_LINE);
    }
    if tool && matches!(ws.tool.kind, ToolKind::Wall | ToolKind::Slab | ToolKind::Space) {
        ids.push(view_keys::HOLD_CONTOUR_DETECTION);
    }
    if ws.input.captures_keys(ws.consumer()) || (ws.takes_points() && ws.input.cycles()) {
        ids.push(view_keys::NEXT_FIELD);
    } else {
        ids.push(view_keys::CYCLE_CANDIDATES);
    }
    ids.extend([view_keys::REMOVE_LAST, view_keys::FINISH, view_keys::CANCEL_STEP]);
    ids
}

/// Runs the local command `id` of the plan view, pressed or invoked.
fn local_command(
    ws: &mut Workspace,
    state: &mut PlanViewState,
    input: Option<&PlanInput>,
    cursor_world: Option<DVec2>,
    id: CommandId,
) {
    let key = match id {
        view_keys::CYCLE_REFERENCE_LINE => return ws.cycle_wall_reference_line(),
        view_keys::HOLD_CONTOUR_DETECTION => {
            ws.tool.detection.held = true;
            return;
        }
        view_keys::CYCLE_CANDIDATES => {
            // The next click selects the highlighted candidate (SEL-001).
            // The cycle continues where it was kept while the cursor is
            // still there, and starts anew at the cursor elsewhere, as the
            // hover and the click read it.
            if let Some(world) = cursor_world {
                let tolerance = PICK_TOLERANCE_PX / state.camera.scale;
                state.pick = Some(match state.pick {
                    Some((p, i)) if p.distance(world) <= tolerance => (p, i + 1),
                    _ => (world, 1),
                });
            }
            return;
        }
        view_keys::NEXT_FIELD => KeyInput::Tab,
        view_keys::REMOVE_LAST => KeyInput::Backspace,
        view_keys::FINISH if matches!(state.area, Some(AreaInput::Polygon { .. })) => {
            state.finish_area = true;
            return;
        }
        view_keys::FINISH => KeyInput::Enter,
        // Esc ends a latched transfer mode first (ELM-003), then the area
        // selection being drawn (SEL-003); Enter closes its polygon.
        view_keys::CANCEL_STEP if ws.transfer.cancel() => return,
        view_keys::CANCEL_STEP if state.area.take().is_some() => return,
        // SEL-005: with the region tool and nothing pending, Esc removes
        // the selection region.
        view_keys::CANCEL_STEP if state.region_drag.take().is_some() => return,
        view_keys::CANCEL_STEP
            if ws.tool.kind == ToolKind::Region && ws.active_consumer == Consumer::Tool && ws.remove_region() =>
        {
            return;
        }
        view_keys::CANCEL_STEP => KeyInput::Escape,
        _ => return,
    };
    send_key(ws, input, key);
}

/// Passes `key` to point input, or reports that Esc has nothing to cancel
/// while no tool takes points.
fn send_key(ws: &mut Workspace, input: Option<&PlanInput>, key: KeyInput) {
    let effect = match input {
        Some(input) => {
            let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
            ws.input.key(key, ws.active_consumer.get_mut(&mut ws.tool), &ctx)
        }
        None if key == KeyInput::Escape => Effect::NothingToCancel,
        None => Effect::None,
    };
    apply(ws, effect);
}

/// The plan's context menu. The user origin items come first, above the
/// input and selection items; while a transient consumer takes points, the
/// hovered element is not selected (INP-014).
fn context_menu(ui: &mut Ui, ws: &mut Workspace, pane: Pane) {
    if ui.button("Place user origin").clicked() {
        ws.place_user_origin();
        ui.close();
    }
    if ui
        .add_enabled(
            ws.frames.user_origin.is_placed(),
            egui::Button::new("Reset user origin"),
        )
        .clicked()
    {
        ws.reset_user_origin();
        ui.close();
    }
    ui.separator();
    if ws.active_consumer != Consumer::Tool {
        if ui.button("Cancel input").clicked() {
            ws.end_consumer();
            ui.close();
        }
        return;
    }
    if ws.tool.is_drawing() {
        if ui.button("Finish").clicked() {
            ws.input = PointInput::default();
            let outcome = ws.tool.finish(&ws.doc.project);
            if let Outcome::Execute(command) = outcome {
                execute_tool_command(ws, command);
            }
            ui.close();
        }
        if ui.button("Cancel input").clicked() {
            ws.reset_input();
            ui.close();
        }
        ui.separator();
    }
    if let Some(id) = ws.hover {
        ws.select_for_menu(pane, id);
    }
    let has_selection = !ws.selection.is_empty();
    if ui.add_enabled(has_selection, egui::Button::new("Delete")).clicked() {
        ws.delete_selection();
        ui.close();
    }
    if ui.add_enabled(has_selection, egui::Button::new("Settings…")).clicked() {
        ws.requests.push(Request::Settings);
        ui.close();
    }
    if ui
        .add_enabled(has_selection, egui::Button::new("Zoom to selection"))
        .clicked()
    {
        ws.requests.push(Request::ZoomTo(ws.selected_ids()));
        ui.close();
    }
    super::group_menu_items(ui, ws);
    ui.separator();
    if ui.button("Select all").clicked() {
        ws.select_all();
        ui.close();
    }
    if ui.button("Fit to window").clicked() {
        ws.requests.push(Request::ZoomTo(Vec::new()));
        ui.close();
    }
    if let Some(view) = ws.doc.project.views.first().map(|v| v.id)
        && ui.button("Show in 3D").clicked()
    {
        ws.requests.push(Request::OpenPane(Pane::View3d(view)));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SEL-001, ELM-013: the hover label names the element, then its lock,
    /// then its place among the candidates, with the cycling key when one
    /// is bound and without it otherwise.
    #[test]
    fn the_hover_label_orders_name_lock_and_place() {
        use archicraft_model::samples::FixtureBuilder;

        let mut fixture = FixtureBuilder::new("hover-label");
        let ground = fixture.project().storeys.ground();
        let wall = fixture.wall(ground, DVec2::ZERO, DVec2::new(4.0, 0.0));
        fixture.edit(wall, |e| e.locked = true);
        let project = fixture.finish();
        let element = project.element(wall).unwrap();
        let name = format!("{} · Wall", element.name);
        assert_eq!(hover_label(&project, element, None, None), format!("{name}\nLocked"));
        assert_eq!(
            hover_label(&project, element, Some((2, 3)), None),
            format!("{name}\nLocked\n2/3")
        );
        assert_eq!(
            hover_label(&project, element, Some((1, 3)), Some("Tab".to_owned())),
            format!("{name}\nLocked\n1/3 · Tab for next")
        );
    }

    /// VIEW-013: pan moves the camera's centre and zoom, fit, zoom to
    /// elements and previous and next zoom change its points per metre, but
    /// none of them changes the view's drawing scale.
    #[test]
    fn navigation_never_changes_the_drawing_scale() {
        use archicraft_geometry::{ModelGeometry, ViewRange, plan_drawing};
        use archicraft_model::samples::FixtureBuilder;

        let mut fixture = FixtureBuilder::new("plan-scale");
        let ground = fixture.project().storeys.ground();
        let wall = fixture.wall(ground, DVec2::ZERO, DVec2::new(8.0, 0.0));
        let project = fixture.project().clone();
        let geometry = ModelGeometry::evaluate(&project);
        let plan = plan_drawing(
            &project,
            &geometry,
            ground,
            ViewRange::for_storey(&project, ground),
            |_| true,
        );
        let rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(800.0, 600.0));
        let scale = DrawingScale::new(50).unwrap();
        let mut state = PlanViewState {
            scale,
            last_rect: rect,
            ..PlanViewState::default()
        };
        let mut camera = state.camera;
        let mut step = |state: &mut PlanViewState, name: &str, center_moves: bool| {
            if center_moves {
                assert_ne!(state.camera.center, camera.center, "{name} moves the centre");
            } else {
                assert_ne!(state.camera.scale, camera.scale, "{name} zooms");
            }
            assert_eq!(state.scale, scale, "{name} keeps the drawing scale");
            camera = state.camera;
        };

        state.camera.pan(egui::Vec2::new(30.0, -12.0));
        step(&mut state, "pan", true);
        state.camera.zoom_at(rect, Pos2::new(100.0, 200.0), 2.0);
        step(&mut state, "zoom_at", false);
        state.zoom_by(1.25);
        step(&mut state, "zoom_by", false);
        state.fit(rect, &plan);
        step(&mut state, "fit", false);
        state.zoom_to(rect, &plan, &[wall]);
        step(&mut state, "zoom_to", false);
        state.previous_zoom();
        step(&mut state, "previous_zoom", false);
        state.next_zoom();
        step(&mut state, "next_zoom", false);
    }

    /// VIEW-013: a plan lays annotation text out at its own drawing scale:
    /// 2.5 mm stand for half the model length at 1:50 as at 1:100, so at the
    /// same zoom the text is half as large on screen.
    #[test]
    fn plan_text_follows_the_views_drawing_scale() {
        use archicraft_model::{AnchorPos, TextAlign};

        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let text = TextBlock {
            content: "Living".to_owned(),
            size_mm: 2.5,
            line_spacing: 1.0,
            align: TextAlign::Left,
            anchor: DVec2::ZERO,
            anchor_pos: AnchorPos::BottomLeft,
            angle: 0.0,
        };
        let mut state = PlanViewState {
            camera: Camera2d {
                center: DVec2::ZERO,
                scale: 100.0,
            },
            last_rect: Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(800.0, 600.0)),
            ..PlanViewState::default()
        };
        assert_eq!(state.layout_text(&ctx, &text).unwrap().size, 25.0);
        state.scale = DrawingScale::new(50).unwrap();
        assert_eq!(state.layout_text(&ctx, &text).unwrap().size, 12.5);
    }

    /// INP-001: the plan view's surface maps screen and plane points as its
    /// camera does, on the plane at the storey elevation.
    #[test]
    fn plan_surface_agrees_with_the_camera() {
        let surface = PlanSurface {
            camera: Camera2d {
                center: DVec2::new(3.5, -2.0),
                scale: 64.0,
            },
            rect: Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(810.0, 620.0)),
            elevation: 2.8,
        };
        for p in [Pos2::new(10.0, 20.0), Pos2::new(123.5, 456.25), Pos2::new(810.0, 620.0)] {
            let plane = surface.to_plane(screen(p)).unwrap();
            assert_eq!(plane, surface.camera.to_world(surface.rect, p));
            assert_eq!(
                surface.to_screen(plane),
                screen(surface.camera.to_screen(surface.rect, plane))
            );
            assert!(surface.to_screen(plane).distance(screen(p)) < 1e-3);
        }
        assert_eq!(surface.model_per_pixel(), 1.0 / 64.0);
        assert_eq!(surface.frame(), SurfaceFrame::plan(2.8));
        assert_eq!(surface.frame().to_model(DVec2::new(1.0, 2.0)).z, 2.8);
    }

    /// INP-008: the snap radius is the preference in pixels times the model
    /// length per pixel; at 50 pixels per metre a node 10 pixels from the
    /// cursor is no candidate with the default 8 pixels and is one with 16.
    #[test]
    fn the_snap_radius_follows_the_preference_in_pixels() {
        use archicraft_model::Command;
        use archicraft_model::template::default_metric_project;

        use crate::document::Document;
        use crate::persistence::prefs::Preferences;

        let project = default_metric_project();
        let storey = project.storeys.ground();
        let end = DVec2::new(2.0, 0.0);
        let wall = project.new_wall(storey, DVec2::ZERO, end, 0);
        let mut ws = Workspace::new(Document::new(project, 10), Preferences::default());
        assert!(ws.execute(Command::AddElements(vec![wall])));
        ws.select_tool(ToolKind::Wall);
        let surface = PlanSurface {
            camera: Camera2d {
                center: DVec2::ZERO,
                scale: 50.0,
            },
            rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)),
            elevation: 0.0,
        };
        let cursor = end + DVec2::new(10.0 / 50.0, 0.0);
        assert_eq!(ws.prefs.snap_radius, 8.0);
        for (pixels, found) in [(8.0, false), (16.0, true)] {
            ws.prefs.snap_radius = pixels;
            let input = PlanInput::new(&mut ws, storey, &surface, 6.0);
            let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
            assert_eq!(ctx.radius, f64::from(pixels) * surface.model_per_pixel());
            let resolved = ws.input.resolve(cursor, Modifiers::default(), &ctx);
            let node = resolved
                .candidates
                .iter()
                .any(|s| s.kind == SnapKind::Node && s.point == end);
            assert_eq!(node, found, "{pixels} px: {:?}", resolved.candidates);
        }
    }

    /// SEL-005, UI-010, NFR-A11Y-003: the selection region's colour keeps a
    /// contrast of 3:1 against the canvas in both themes and differs in hue
    /// from the selection's blue.
    #[test]
    fn the_region_colour_stands_out_on_both_canvases() {
        fn luminance(c: Color32) -> f64 {
            let channel = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
        }
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            let palette = Palette::new(&visuals);
            let (a, b) = (luminance(palette.region), luminance(palette.paper));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= 3.0, "dark mode {}: {ratio:.2}", visuals.dark_mode);
            assert!(palette.region.r() > palette.region.b() / 2 && palette.selection.b() > palette.selection.r());
            assert_ne!(palette.region, palette.selection);
        }
    }

    /// INP-006: a guide is drawn dashed, along its part inside the view:
    /// a constraint ray from its origin to the view's edge.
    #[test]
    fn guides_are_drawn_dashed_inside_the_view() {
        let ray = GuideShape::ray(DVec2::ZERO, DVec2::X);
        let to_screen = |q: DVec2| Pos2::new(100.0 + 10.0 * q.x as f32, 100.0 - 10.0 * q.y as f32);
        let (min, max) = (DVec2::new(-5.0, -2.0), DVec2::new(4.0, 2.0));
        let dashes = guide_dashes(&ray, min, max, to_screen, Color32::RED);
        assert!(dashes.len() > 1, "dashed, not one line: {dashes:?}");
        let mut xs = Vec::new();
        for dash in &dashes {
            let Shape::LineSegment { points, .. } = dash else {
                panic!("{dash:?} is no line");
            };
            for p in points {
                assert!((p.y - 100.0).abs() < 1e-4, "{p:?} is off the ray");
                xs.push(p.x);
            }
        }
        let (first, last) = xs.iter().fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!((first - 100.0).abs() < 1e-3, "starts at the origin: {first}");
        assert!(last <= 140.0 + 1e-3 && last > 130.0, "ends at the view's edge: {last}");
        assert!(
            guide_dashes(
                &ray,
                DVec2::new(-5.0, 1.0),
                DVec2::new(4.0, 2.0),
                to_screen,
                Color32::RED
            )
            .is_empty()
        );
    }

    /// INP-024, INP-009: only area elements offer centroids, so on the
    /// 11.5 cm interior wall of two_storey_shell, at fit-to-window zoom in a
    /// 1000 by 700 pixel plan with the default 8 pixel radius, hovering the
    /// middle of its east face snaps to the face midpoint, although the
    /// wall's cut centroid would lie within the radius.
    #[test]
    fn a_thin_walls_face_midpoint_is_not_hidden_by_its_centroid() {
        use archicraft_geometry::geo::Centroid;
        use archicraft_geometry::plan::polygon_rings;
        use archicraft_model::samples;

        use crate::document::Document;
        use crate::persistence::prefs::Preferences;

        let project = samples::two_storey_shell();
        let storey = project.storeys.ground();
        let mut ws = Workspace::new(Document::new(project, 10), Preferences::default());
        ws.select_tool(ToolKind::Wall);
        let plan = ws.doc.plan(storey);
        let (min, max) = plan.bounds().unwrap();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let mut camera = Camera2d::default();
        camera.fit(rect, min, max);
        let surface = PlanSurface {
            camera,
            rect,
            elevation: 0.0,
        };

        let interior = (ws.doc.project.elements_on(storey))
            .find(|e| {
                e.as_wall()
                    .is_some_and(|w| w.start == DVec2::new(5.0, 0.0) && w.end == DVec2::new(5.0, 6.0))
            })
            .unwrap()
            .id;
        let cut = &plan.element(interior).unwrap().cut[0];
        let ring = polygon_rings(cut).remove(0);
        let east = |p: &DVec2| (p.x - 5.0575).abs() < 1e-9;
        let face = (0..ring.len())
            .map(|i| [ring[i], ring[(i + 1) % ring.len()]])
            .filter(|[a, b]| east(a) && east(b))
            .max_by(|[a, b], [c, d]| a.distance(*b).total_cmp(&c.distance(*d)))
            .unwrap();
        let midpoint = (face[0] + face[1]) / 2.0;
        let centroid = cut.centroid().unwrap();

        assert_eq!(ws.prefs.snap_radius, 8.0);
        let input = PlanInput::new(&mut ws, storey, &surface, 6.0);
        let ctx = input.ctx(&ws.doc.project, ws.frames, &ws.active_consumer, &ws.tool);
        let wall_centroid = DVec2::new(centroid.x(), centroid.y());
        assert!(midpoint.distance(wall_centroid) < ctx.radius, "{} m", ctx.radius);
        let resolved = ws.input.resolve(midpoint, Modifiers::default(), &ctx);
        let found = &resolved.candidates;
        assert!(found.iter().all(|s| s.kind != SnapKind::Centroid), "{found:?}");
        assert_eq!(resolved.snap.kind, SnapKind::Midpoint, "{found:?}");
        assert!(resolved.snap.point.distance(midpoint) < 1e-9, "{resolved:?}");
    }

    /// INP-010: the hovered edge's division points are drawn as ticks
    /// across it, one per point: three for four equal parts.
    #[test]
    fn division_points_are_drawn_as_ticks_across_the_edge() {
        let line = archicraft_geometry::plan::PlanElement {
            projected: vec![[DVec2::ZERO, DVec2::new(4.0, 0.0)]],
            ..archicraft_geometry::plan::PlanElement::new(ElementId::new())
        };
        let mut index = SnapIndex::default();
        index.sync(0, &[&line]);
        let settings = InputSettings {
            division: crate::input::DivisionMode::Equal(4),
            ..InputSettings::default()
        };
        let hovered = index.hover(DVec2::new(1.3, 0.05), 0.2, None, &[], settings).unwrap();
        let to_screen = |q: DVec2| Pos2::new(100.0 + 10.0 * q.x as f32, 100.0 - 10.0 * q.y as f32);
        let ticks = division_ticks(&hovered, to_screen, Color32::RED);
        assert_eq!(ticks.len(), 3);
        for (tick, x) in ticks.iter().zip([110.0, 120.0, 130.0]) {
            let Shape::LineSegment { points, .. } = tick else {
                panic!("{tick:?} is no line");
            };
            let expected = [Pos2::new(x, 96.0), Pos2::new(x, 104.0)];
            assert!(
                *points == expected || *points == [expected[1], expected[0]],
                "{points:?} is not across the edge at x = {x}"
            );
        }
    }
}
