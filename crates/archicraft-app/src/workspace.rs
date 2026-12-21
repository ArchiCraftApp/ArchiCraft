//! Workspace state shared by views and panels: the open document, the active
//! tool, the selection, and per-view state.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use archicraft_model::command::CommandNote;
use archicraft_model::{
    Command, CommandError, Element, ElementId, ElementKind, GroupId, KindTag, Message, SelItem, Selection, StoreyId,
    ViewId,
};

use crate::commands::{CommandId, Keymap, Origin, Target};
use crate::document::Document;
use crate::input::{Frame2d, InputConsumer, PointInput, SnapIndex};
use crate::persistence::prefs::Preferences;
use crate::region::SelectionRegion;
use crate::tools::palette::ReshapeState;
use crate::tools::{MoveRegionTool, ReshapeTool, TextEditor, ToolKind, ToolState, UserOriginTool};
use crate::tr;
use crate::views::filter::{AcceptAll, ViewFilter};
use crate::views::plan::PlanViewState;
use crate::views::render3d::{GpuScene, Renderer3d};
use crate::views::transfer::TransferState;
use crate::views::view3d::View3dState;

/// A view shown in a tab (UI-006, VIEW-002).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pane {
    Plan(StoreyId),
    View3d(ViewId),
}

/// A message in the status line.
#[derive(Clone, Debug)]
pub struct Status {
    pub text: String,
    pub error: bool,
    pub since: Instant,
}

/// Requests from panes and panels that the application handles after the
/// frame's UI is laid out.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    OpenPane(Pane),
    ZoomTo(Vec<ElementId>),
    /// Open the full settings dialog of the active tool or the selection
    /// (UI-003).
    Settings,
    /// Write the preferences, changed outside the Preferences dialog, to
    /// their file.
    SavePreferences,
    /// Run a command from a panel or dialog, which has no access to the
    /// application (UI-017).
    Invoke(CommandId, Target, Origin),
}

/// The frames point input measures in, shared by all plan views: session
/// state, not written to IFCX and reset when the document is replaced
/// (INP-014).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputFrames {
    /// The user origin; the default frame is the project origin.
    pub user_origin: Frame2d,
}

/// The consumer taking the points of the plan views (INP-001): the active
/// tool, or a transient consumer that suspends it until it is done.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Consumer {
    #[default]
    Tool,
    /// Placing the user origin (INP-014).
    UserOrigin(UserOriginTool),
    /// Moving the selection region (SEL-005).
    MoveRegion(MoveRegionTool),
    /// Moving a node or a wall end (EDT-009, WAL-033).
    Reshape(ReshapeTool),
}

impl Consumer {
    /// The consumer itself, `tool` while no transient consumer is active.
    pub fn get<'a>(&'a self, tool: &'a ToolState) -> &'a dyn InputConsumer {
        match self {
            Consumer::Tool => tool,
            Consumer::UserOrigin(origin) => origin,
            Consumer::MoveRegion(region) => region,
            Consumer::Reshape(reshape) => reshape,
        }
    }

    /// The consumer itself to feed points and keys to.
    pub fn get_mut<'a>(&'a mut self, tool: &'a mut ToolState) -> &'a mut dyn InputConsumer {
        match self {
            Consumer::Tool => tool,
            Consumer::UserOrigin(origin) => origin,
            Consumer::MoveRegion(region) => region,
            Consumer::Reshape(reshape) => reshape,
        }
    }

    /// The storey the input in progress started on.
    pub fn storey(&self, tool: &ToolState) -> Option<StoreyId> {
        match self {
            Consumer::Tool => tool.input_storey(),
            Consumer::UserOrigin(origin) => origin.storey,
            Consumer::MoveRegion(region) => region.storey,
            Consumer::Reshape(reshape) => Some(reshape.storey),
        }
    }
}

/// The key of the uploaded 3D scene: model revision and highlighted elements.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SceneKey {
    pub revision: u64,
    pub selection: Vec<ElementId>,
    /// The element a parameter transfer would take in the 3D view under the
    /// pointer, tinted as its candidate (ELM-003).
    pub hover: Option<ElementId>,
}

impl SceneKey {
    /// The scene every 3D view shows: the selection is the one of the plans,
    /// so it stays synchronised between views (UI-007). Its elements are
    /// sorted, so that the order they were selected in does not rebuild the
    /// scene.
    pub fn of(ws: &Workspace) -> Self {
        let mut selection = ws.selection.elements();
        selection.sort();
        Self {
            revision: ws.doc.project.revision,
            selection,
            hover: ws.hover_3d.map(|(_, id)| id),
        }
    }
}

#[derive(Debug)]
pub struct Workspace {
    pub doc: Document,
    pub prefs: Preferences,
    pub tool: ToolState,
    /// Parameter pick-up and inject (ELM-003), beside the tool so that a
    /// creation tool keeps its input in progress while a click transfers.
    pub transfer: TransferState,
    /// The consumer taking points: the tool or a transient one (INP-001).
    pub active_consumer: Consumer,
    /// The user origin and later frames of point input (INP-014).
    pub frames: InputFrames,
    /// Point input for the active tool: typed values and the last cursor
    /// position (INP-001).
    pub input: PointInput,
    /// The selected elements and parts (SEL-008), shared by all views so
    /// that switching views keeps it (VIEW-045). Selection changes are no
    /// undo steps.
    pub selection: Selection,
    /// The persistent selection region (SEL-005), if one is drawn: Select
    /// all takes only what lies in it (SEL-004). Workspace state in model
    /// coordinates, neither saved nor an undo step.
    pub selection_region: Option<SelectionRegion>,
    /// The edit palette open on a handle of the selection (EDT-008).
    pub reshape: ReshapeState,
    /// The elements in the selection region, kept with the region and the
    /// model revision they were found for, so that they are found again
    /// only when either changes (SEL-005).
    region_members: Option<(SelectionRegion, u64, Vec<ElementId>)>,
    /// The view filter of each pane that has one (SEL-007); the others
    /// accept every element. Kept here rather than in the panes' states,
    /// which a pane takes out of the workspace while it runs its frame.
    view_filters: HashMap<Pane, Arc<dyn ViewFilter>>,
    /// Groups are suspended: a click selects the member alone (ELM-015).
    /// Session state, not saved with the project.
    pub groups_suspended: bool,
    pub hover: Option<ElementId>,
    /// The 3D view under the pointer and the element a click there would
    /// transfer settings to or from (ELM-003); the view clears it when the
    /// pointer leaves it or no transfer mode is on.
    pub hover_3d: Option<(ViewId, ElementId)>,
    pub plan_views: HashMap<StoreyId, PlanViewState>,
    /// The snap targets of each storey, following the model's revisions
    /// (NFR-PERF-005).
    snap_indexes: HashMap<StoreyId, Arc<SnapIndex>>,
    pub views_3d: HashMap<ViewId, View3dState>,
    pub renderer: Option<Renderer3d>,
    pub scene: Option<(SceneKey, GpuScene)>,
    /// The storey new elements go to: the storey of the plan used last.
    pub active_storey: StoreyId,
    /// The view used last; view commands apply to it.
    pub active_pane: Option<Pane>,
    pub status: Option<Status>,
    pub requests: Vec<Request>,
    /// The keys of the commands; the plan view matches its local keys
    /// against it (UI-009).
    pub keymap: Keymap,
    /// Local commands of the views invoked other than by their key (the
    /// palette), for the active view to run: the active plan view runs them
    /// all, the active 3D view `input.cancel-step`, which ends a latched
    /// parameter transfer there (ELM-003); the app drops them at the end of
    /// the frame (HW-003).
    pub view_commands: Vec<CommandId>,
    /// Frame and latency samples (NFR-PERF-001).
    #[cfg(feature = "perf")]
    pub perf: crate::perf::PerfRecorder,
}

impl Workspace {
    pub fn new(doc: Document, prefs: Preferences) -> Self {
        let active_storey = doc.project.storeys.ground();
        Self {
            doc,
            prefs,
            tool: ToolState::default(),
            transfer: TransferState::default(),
            active_consumer: Consumer::Tool,
            frames: InputFrames::default(),
            input: PointInput::default(),
            selection: Selection::new(),
            selection_region: None,
            reshape: ReshapeState::default(),
            region_members: None,
            view_filters: HashMap::new(),
            groups_suspended: false,
            hover: None,
            hover_3d: None,
            plan_views: HashMap::new(),
            snap_indexes: HashMap::new(),
            views_3d: HashMap::new(),
            renderer: None,
            scene: None,
            active_storey,
            active_pane: Some(Pane::Plan(active_storey)),
            status: None,
            requests: Vec::new(),
            keymap: Keymap::default(),
            view_commands: Vec::new(),
            #[cfg(feature = "perf")]
            perf: crate::perf::PerfRecorder::from_env(),
        }
    }

    /// Replaces the document, for example after New or Open. View state is
    /// reset; the GPU renderer is kept.
    pub fn replace_document(&mut self, doc: Document) {
        self.doc = doc;
        self.reset_input();
        // An open text editor belongs to the replaced project (ANN-007).
        self.tool.editor = None;
        self.frames = InputFrames::default();
        self.selection = Selection::new();
        self.selection_region = None;
        self.reshape = ReshapeState::default();
        self.region_members = None;
        self.view_filters.clear();
        self.hover = None;
        self.hover_3d = None;
        self.plan_views.clear();
        self.snap_indexes.clear();
        self.views_3d.clear();
        self.scene = None;
        self.active_storey = self.doc.project.storeys.ground();
        self.active_pane = Some(Pane::Plan(self.active_storey));
        self.requests.clear();
    }

    /// The snap targets of `storey` at the current revision (INP-008). The
    /// index is built once and then updated per revision, only for the
    /// elements whose targets changed (NFR-PERF-005).
    pub fn snap_index(&mut self, storey: StoreyId) -> Arc<SnapIndex> {
        let revision = self.doc.project.revision;
        if let Some(index) = self.snap_indexes.get(&storey)
            && index.revision() == Some(revision)
        {
            return index.clone();
        }
        let plan = self.doc.plan(storey);
        let project = &self.doc.project;
        self.snap_indexes.retain(|s, _| project.storeys.get(*s).is_some());
        let index = self.snap_indexes.entry(storey).or_default();
        Arc::make_mut(index).update(project, storey, &plan);
        index.clone()
    }

    /// Switches to the tool `kind`, discarding the input in progress. An open
    /// wall chain keeps its walls (UND-003) and an open text editor its text
    /// (ANN-007); while the project rejects them, the tool stays with them
    /// pending.
    pub fn select_tool(&mut self, kind: ToolKind) {
        self.active_consumer = Consumer::Tool;
        if !self.end_chain() || !self.commit_text_editor() {
            return;
        }
        self.tool.select(kind);
        self.input = PointInput::default();
        // The edit palette belongs to the Select tool's clicks (EDT-008).
        self.reshape.palette = None;
    }

    /// Ends an open wall chain, creating its walls as one undo step
    /// (UND-003). When the project rejects the walls, the chain stays
    /// pending with its points and the status line names the error; returns
    /// whether no chain is pending any more.
    pub fn end_chain(&mut self) -> bool {
        let (points, storey) = (self.tool.points.clone(), self.tool.storey);
        let Some(command) = self.tool.end_chain(&self.doc.project) else {
            return true;
        };
        if self.execute(command) {
            return true;
        }
        self.tool.points = points;
        self.tool.storey = storey;
        false
    }

    /// Discards the points and typed values of the input in progress,
    /// also of a transient consumer.
    pub fn reset_input(&mut self) {
        self.active_consumer = Consumer::Tool;
        self.tool.reset();
        self.input = PointInput::default();
    }

    /// Opens the inline editor on the text `id` (ANN-007), committing an
    /// editor already open; does nothing for an element that is no text or
    /// cannot be edited, or while the open editor's text is rejected.
    pub fn edit_text(&mut self, id: ElementId) {
        if !self.commit_text_editor() {
            return;
        }
        let project = &self.doc.project;
        if let Some(element) = project.element(id).filter(|e| project.is_editable(e)) {
            self.tool.editor = TextEditor::edit(element);
        }
    }

    /// Closes the inline text editor and commits its content as one undo
    /// step (ANN-007): a new text, or the edited text's new content. Blank
    /// or unchanged content creates and changes nothing. When the project
    /// rejects the text, the editor stays open with its content and the
    /// status line names the error; returns whether no editor is open any
    /// more.
    pub fn commit_text_editor(&mut self) -> bool {
        let Some(mut editor) = self.tool.editor.take() else {
            return true;
        };
        if let Some(command) = editor.command()
            && !self.execute(command)
        {
            editor.wants_focus = true;
            self.tool.editor = Some(editor);
            return false;
        }
        true
    }

    /// Closes the inline text editor without changing the project (ANN-007).
    pub fn cancel_text_editor(&mut self) {
        self.tool.editor = None;
    }

    /// The consumer taking points now (INP-001).
    pub fn consumer(&self) -> &dyn InputConsumer {
        self.active_consumer.get(&self.tool)
    }

    /// Whether the plan views take points rather than select: a drawing
    /// tool or a transient consumer is active. The selection region tool
    /// draws its region as an area selection does (SEL-005).
    pub fn takes_points(&self) -> bool {
        self.active_consumer != Consumer::Tool || !matches!(self.tool.kind, ToolKind::Select | ToolKind::Region)
    }

    /// Starts placing the user origin (INP-014). The tool and its points
    /// wait until the origin is placed or the placing is cancelled.
    pub fn place_user_origin(&mut self) {
        self.active_consumer = Consumer::UserOrigin(UserOriginTool::default());
        self.input = PointInput::default();
    }

    /// Resets the user origin to the project origin (INP-014). Nothing in
    /// the model changes, so there is no undo step.
    pub fn reset_user_origin(&mut self) {
        self.frames.user_origin = Frame2d::default();
        self.info(tr!("status-user-origin-reset"));
    }

    /// Ends a transient consumer and goes back to the tool.
    pub fn end_consumer(&mut self) {
        if self.active_consumer != Consumer::Tool {
            self.active_consumer = Consumer::Tool;
            self.input = PointInput::default();
        }
    }

    /// Takes the result of a transient consumer that is done: the placed
    /// user origin becomes the frame of absolute input and display
    /// (INP-014).
    pub fn settle_consumer(&mut self) {
        if let Consumer::UserOrigin(tool) = &self.active_consumer
            && let Some(frame) = tool.placed()
        {
            self.frames.user_origin = frame;
            self.end_consumer();
            self.info(tr!("status-user-origin-placed"));
        }
        if let Consumer::MoveRegion(tool) = &self.active_consumer
            && let Some(by) = tool.moved()
        {
            if let Some(region) = &mut self.selection_region {
                region.translate(by);
            }
            self.end_consumer();
        }
    }

    /// Starts moving the selection region by two points or a typed distance
    /// (SEL-005); the tool and its points wait meanwhile. Does nothing
    /// without a region.
    pub fn move_region(&mut self) {
        if let Some(region) = &self.selection_region {
            self.active_consumer = Consumer::MoveRegion(MoveRegionTool::new(region.shape.corners()));
            self.input = PointInput::default();
        }
    }

    /// Starts `tool`, which moves a node or a wall end (EDT-009); the tool
    /// and its points wait meanwhile.
    pub fn start_reshape(&mut self, tool: ReshapeTool) {
        self.active_consumer = Consumer::Reshape(tool);
        self.input = PointInput::default();
    }

    /// Runs the reshape tool's `command` (EDT-009). Once it ran, the tool
    /// ends and the selected parts it moved are replaced by their follow-up
    /// parts ([`CommandNote::FollowUp`]), as they lie after repair; what the
    /// edit made stale is dropped. A command that moved nothing ends the
    /// tool and leaves the selection. When the project rejects it, the
    /// status line says why and the tool stays for another point.
    pub fn finish_reshape(&mut self, command: Command) {
        let targets = match &command {
            Command::Reshape { targets, .. } => targets.clone(),
            _ => Vec::new(),
        };
        match self.run(command) {
            // The project rejected it: the tool stays for another point.
            None => return,
            // Nothing moved, so there are no follow-up parts to take.
            Some(false) => return self.end_consumer(),
            Some(true) => {}
        }
        let mut follow_ups: Vec<SelItem> = self
            .doc
            .history
            .last_notes()
            .iter()
            .filter_map(|entry| match entry {
                CommandNote::FollowUp(item) => Some(*item),
                _ => None,
            })
            .collect();
        let retargeted: Vec<SelItem> = self
            .selection
            .items()
            .map(|&item| {
                let moved = targets.iter().any(|t| item == SelItem::part(t.element, t.part));
                match follow_ups.iter().position(|f| f.element == item.element) {
                    Some(i) if moved => follow_ups.remove(i),
                    _ => item,
                }
            })
            .collect();
        self.selection.clear();
        for item in retargeted {
            self.selection.insert(item);
        }
        self.prune_selection();
        self.end_consumer();
    }

    /// Ends the reshape tool once the model changed under it, by another
    /// edit, an undo or a redo: its parts may be numbered otherwise now.
    pub fn end_stale_reshape(&mut self) {
        if let Consumer::Reshape(tool) = &self.active_consumer
            && tool.is_stale(&self.doc.project)
        {
            self.end_consumer();
        }
    }

    /// Removes the selection region (SEL-005); select all and Delete act on
    /// the view and the selection again. Returns whether there was one.
    pub fn remove_region(&mut self) -> bool {
        if matches!(self.active_consumer, Consumer::MoveRegion(_)) {
            self.end_consumer();
        }
        self.selection_region.take().is_some()
    }

    /// The elements in the selection region (SEL-005,
    /// [`SelectionRegion::members`]), none without one. They are found again
    /// only when the region or the model changed.
    pub fn region_members(&mut self) -> Vec<ElementId> {
        let Some(region) = &self.selection_region else {
            return Vec::new();
        };
        let revision = self.doc.project.revision;
        if let Some((cached, at, members)) = &self.region_members
            && cached == region
            && *at == revision
        {
            return members.clone();
        }
        let region = region.clone();
        let members = region.members(&mut self.doc);
        self.region_members = Some((region, revision, members.clone()));
        members
    }

    /// What an edit command acts on (SEL-005): with a selection region the
    /// elements in it that the active pane lets select (SEL-007), and of
    /// them only the selected ones while something is selected; without a
    /// region the selection. Locked elements are among them: the command
    /// keeps them through [`Workspace::editable_subset`] (ELM-013).
    pub fn command_subject(&mut self) -> Vec<ElementId> {
        if self.selection_region.is_none() {
            return self.selected_ids();
        }
        let pane = self.active_pane;
        let members = self.region_members();
        members
            .into_iter()
            .filter(|id| self.selectable(*id, pane))
            .filter(|id| self.selection.is_empty() || self.selection.contains_element(*id))
            .collect()
    }

    /// Moves the wall tool's reference line to its next location (WAL-007). The tool defaults are part of the
    /// project, so the change is an undoable command.
    pub fn cycle_wall_reference_line(&mut self) {
        let mut defaults = self.doc.project.tool_defaults.clone();
        let Some(ElementKind::Wall(wall)) = defaults.get_mut(KindTag::Wall).map(|slot| &mut slot.kind) else {
            return;
        };
        wall.reference_line = wall.reference_line.next();
        let label = tr!(wall.reference_line.label_key());
        if self.execute(Command::SetToolDefaults(defaults)) {
            self.info(tr!("status-wall-reference-line", location = label));
        }
    }

    /// A count for the status line in the user's number format; the
    /// catalogue gets it as text beside the number that selects the plural
    /// (NFR-L10N-001, NFR-L10N-004).
    pub(crate) fn count_text(&self, count: usize) -> String {
        self.prefs.number_format().format_decimal(count as f64, 0)
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.status = Some(Status {
            text: text.into(),
            error: false,
            since: Instant::now(),
        });
    }

    pub fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::warn!("{text}");
        self.status = Some(Status {
            text,
            error: true,
            since: Instant::now(),
        });
    }

    /// Renders a model or IFCX message with the project units and the user's number
    /// format (NFR-L10N-001).
    pub fn render(&self, message: &Message) -> String {
        crate::i18n::render(message, &self.doc.project.settings.units, &self.prefs.number_format())
    }

    /// Executes a command and reports a rejection in the status line
    /// (NFR-REL-005), rendered from the error's message key with the limits
    /// in the project units (NFR-L10N-001). Returns true on success.
    pub fn execute(&mut self, command: Command) -> bool {
        self.run(command) == Some(true)
    }

    /// Executes a command as [`Workspace::execute`] does: `Some(true)` when
    /// it changed the project, `Some(false)` when it had nothing to change,
    /// `None` when the project rejected it, which the status line reports.
    pub fn run(&mut self, command: Command) -> Option<bool> {
        let label = self.render(&command.label());
        #[cfg(feature = "perf")]
        let started = Instant::now();
        match self.doc.execute(command) {
            Ok(()) => {
                #[cfg(feature = "perf")]
                self.perf.edit_executed(self.doc.project.revision, started);
                self.info(label);
                Some(true)
            }
            Err(CommandError::NoChange) => Some(false),
            Err(e) => {
                let reason = self.render(&e.message());
                self.error(tr!("status-rejected", command = label, reason = reason));
                None
            }
        }
    }

    pub fn undo(&mut self) {
        match self.doc.undo() {
            Some(label) => self.info(tr!("status-undone", command = self.render(&label))),
            None => self.info(tr!("status-nothing-to-undo")),
        }
        self.prune_selection();
    }

    pub fn redo(&mut self) {
        match self.doc.redo() {
            Some(label) => self.info(tr!("status-redone", command = self.render(&label))),
            None => self.info(tr!("status-nothing-to-redo")),
        }
        self.prune_selection();
    }

    /// Drops selected elements that no longer exist or are hidden by their
    /// layer, and the parts their elements no longer have (SEL-007,
    /// SEL-008). An element that only a view filter hides stays selected:
    /// another view may show it.
    pub fn prune_selection(&mut self) {
        let project = &self.doc.project;
        self.selection.retain_valid(project);
        if let Some(edit) = self.selection.edit_mode()
            && !project.element(edit.element).is_some_and(|e| project.is_visible(e))
        {
            self.selection.leave_edit();
        }
        self.selection
            .retain_elements(|id| project.element(id).is_some_and(|e| project.is_visible(e)));
        if self.hover.is_some_and(|id| project.element(id).is_none()) {
            self.hover = None;
        }
        if self.hover_3d.is_some_and(|(_, id)| project.element(id).is_none()) {
            self.hover_3d = None;
        }
        if project.storeys.get(self.active_storey).is_none() {
            self.active_storey = project.storeys.ground();
        }
    }

    /// The view filter of `pane` (SEL-007): the one set for it, or
    /// [`AcceptAll`].
    pub fn view_filter(&self, pane: Pane) -> &dyn ViewFilter {
        self.view_filters
            .get(&pane)
            .map_or(&AcceptAll, |filter| filter.as_ref())
    }

    /// Gives `pane` the view filter `filter` (SEL-007). The selection stays:
    /// what the filter hides is no longer drawn or picked in that pane, but
    /// other panes may still show it.
    pub fn set_view_filter(&mut self, pane: Pane, filter: Arc<dyn ViewFilter>) {
        self.view_filters.insert(pane, filter);
    }

    /// Whether `element` can be selected in `pane` (SEL-007): its layer is
    /// visible and the pane's view filter accepts it. Locked elements are
    /// selectable; locking rejects edits, not selection (ELM-013).
    pub fn is_selectable(&self, element: &Element, pane: Pane) -> bool {
        let project = &self.doc.project;
        project.is_visible(element) && self.view_filter(pane).accepts(element, project)
    }

    /// Whether the element `id` exists and can be selected in `pane`, or,
    /// without a pane, is not hidden by its layer (SEL-007).
    fn selectable(&self, id: ElementId, pane: Option<Pane>) -> bool {
        let project = &self.doc.project;
        project.element(id).is_some_and(|e| match pane {
            Some(pane) => self.is_selectable(e, pane),
            None => project.is_visible(e),
        })
    }

    /// The selection in model order, for stable display.
    pub fn selected_ids(&self) -> Vec<ElementId> {
        self.doc
            .project
            .elements
            .keys()
            .filter(|id| self.selection.contains_element(**id))
            .copied()
            .collect()
    }

    /// Splits `ids` into the elements that can be edited and the reasons,
    /// one per locked element, why the others cannot (ELM-013, SEL-007):
    /// locked elements are selectable but not editable. Ids of missing
    /// elements are in neither list. Deleting uses it, and so will the
    /// transform, resize and cut actions.
    pub fn editable_subset(&self, ids: &[ElementId]) -> (Vec<ElementId>, Vec<String>) {
        let project = &self.doc.project;
        let (mut editable, mut reasons) = (Vec::new(), Vec::new());
        for element in ids.iter().filter_map(|id| project.element(*id)) {
            match project.edit_lock_reason(element) {
                Some(reason) => reasons.push(self.render(&reason)),
                None => editable.push(element.id),
            }
        }
        (editable, reasons)
    }

    /// What a selection of `ids` in `pane` covers (ELM-015): each grouped
    /// element stands for the members of its outermost group, unless groups
    /// are suspended ([`Project::expand_groups`]). Members `pane` does not
    /// let select, hidden by their layer or by the pane's view filter, are
    /// left out, so that a group does not select what the view does not
    /// show (SEL-007); without a pane only the layer counts. Locked members
    /// are selected like the others, since locking rejects edits, not
    /// selection (ELM-013). Every selection path goes through here, so all
    /// of them treat groups alike.
    ///
    /// [`Project::expand_groups`]: archicraft_model::Project::expand_groups
    pub fn expand_groups(&self, ids: &[ElementId], pane: Option<Pane>) -> Vec<ElementId> {
        let expanded = if self.groups_suspended {
            ids.to_vec()
        } else {
            self.doc.project.expand_groups(ids)
        };
        expanded.into_iter().filter(|id| self.selectable(*id, pane)).collect()
    }

    /// Selects what a click on `hit` in `pane` selects (SEL-001, ELM-015):
    /// the element with its group alone, or with `toggle` (Shift) the
    /// element and its group added to the selection, or removed from it if
    /// the element was selected. A click on nothing, or on what `pane` does
    /// not let select (SEL-007), clears the selection unless it toggles
    /// (SEL-002).
    pub fn click_select(&mut self, pane: Pane, hit: Option<ElementId>, toggle: bool) {
        let Some(id) = hit.filter(|id| self.selectable(*id, Some(pane))) else {
            if !toggle {
                self.selection.clear();
            }
            return;
        };
        let covered = self.expand_groups(&[id], Some(pane));
        if !toggle {
            self.selection.clear();
        }
        if toggle && self.selection.contains_element(id) {
            self.selection.retain_elements(|id| !covered.contains(&id));
        } else {
            self.selection.extend(covered);
        }
    }

    /// Selects the elements an area selection in `pane` caught (SEL-003),
    /// added to the selection with `add` (Shift), except those `pane` does
    /// not let select (SEL-007). A group is selected whole once one of its
    /// members is caught, also when the area selects only what lies fully
    /// inside it (ELM-015).
    pub fn select_area(&mut self, pane: Pane, caught: &[ElementId], add: bool) {
        let caught: Vec<ElementId> = caught
            .iter()
            .copied()
            .filter(|id| self.selectable(*id, Some(pane)))
            .collect();
        let covered = self.expand_groups(&caught, Some(pane));
        if !add {
            self.selection.clear();
        }
        self.selection.extend(covered);
    }

    /// Selects `id` with its group before a context menu in `pane` opens on
    /// it, unless it is selected already (UI-005, ELM-015).
    pub fn select_for_menu(&mut self, pane: Pane, id: ElementId) {
        if !self.selection.contains_element(id) {
            self.click_select(pane, Some(id), false);
        }
    }

    /// Selects the elements `ids` alone, without their groups, for a
    /// selection made outside the views, such as a click on a problem
    /// (SEL-007): the active pane's view filter applies.
    pub fn select_ids(&mut self, ids: &[ElementId]) {
        let pane = self.active_pane;
        let ids: Vec<ElementId> = ids.iter().copied().filter(|id| self.selectable(*id, pane)).collect();
        self.selection.clear();
        self.selection.extend(ids);
    }

    /// The workspace rung of the Esc ladder (SEL-002, INP-003): clears the
    /// selection. Returns whether anything was selected. Plan and 3D views
    /// call it once Esc found nothing else to cancel.
    pub fn clear_selection(&mut self) -> bool {
        let had = !self.selection.is_empty();
        self.selection.clear();
        had
    }

    /// The groups and ungrouped elements the selection consists of
    /// (ELM-015): the outermost group of each grouped element, then the
    /// ungrouped elements, each once. Group needs two of them.
    pub fn selection_items(&self) -> (Vec<GroupId>, Vec<ElementId>) {
        let project = &self.doc.project;
        let (mut groups, mut loose) = (Vec::new(), Vec::new());
        for id in self.selected_ids() {
            match project.outermost_group(id) {
                Some(group) if !groups.contains(&group) => groups.push(group),
                Some(_) => {}
                None => loose.push(id),
            }
        }
        (groups, loose)
    }

    /// Groups the selection (ELM-015), one undo step, and selects the new
    /// group as far as the active pane lets select it (SEL-007).
    pub fn group_selection(&mut self) {
        let group = GroupId::new();
        if self.execute(Command::Group {
            group,
            elements: self.selected_ids(),
        }) {
            let pane = self.active_pane;
            let members: Vec<ElementId> = self
                .doc
                .project
                .group_members(group)
                .into_iter()
                .filter(|id| self.selectable(*id, pane))
                .collect();
            self.selection = members.into_iter().collect();
        }
    }

    /// Removes one level of grouping from every outermost group of the
    /// selection (ELM-015), one undo step per group. The selection stays.
    pub fn ungroup_selection(&mut self) {
        for group in self.selection_items().0 {
            self.execute(Command::Ungroup { group });
        }
    }

    /// Turns the suspension of groups on or off (ELM-015). It is session
    /// state: the project neither changes nor becomes dirty.
    pub fn toggle_groups_suspended(&mut self) {
        self.groups_suspended = !self.groups_suspended;
    }

    /// Deletes the editable elements of the [command subject](Self::command_subject)
    /// as one undo step: the selection, or what lies in the selection region
    /// (SEL-005). Locked elements stay, and the status line names them beside
    /// the deleted ones (ELM-013); with nothing in the region it says so and
    /// nothing changes.
    pub fn delete_selection(&mut self) {
        let subject = self.command_subject();
        if subject.is_empty() && self.selection_region.is_some() {
            self.error(tr!("status-nothing-in-region"));
            return;
        }
        let (ids, reasons) = self.editable_subset(&subject);
        let locked = reasons.len();
        if ids.is_empty() {
            if locked > 0 {
                self.error(tr!("status-selection-locked"));
            }
            return;
        }
        if self.execute(Command::DeleteElements(ids)) {
            self.selection.clear();
            if locked > 0 {
                let kept = tr!(
                    "status-locked-not-deleted",
                    count = locked,
                    count_text = self.count_text(locked),
                );
                self.info(format!("{kept} {}", reasons.join(" ")));
            }
        }
    }

    /// Selects every element of the active tool's kind, or of every kind
    /// with the selection and the measure tool (SEL-004), that the active
    /// view shows: what the plan of a plan pane draws, the elements with a
    /// body in a 3D pane, which draws no texts, and every element without
    /// an active pane. A selection region, if there is one, takes the place of the
    /// view: then the elements partially inside it on its storeys are
    /// selected ([`SelectionRegion::members`]). Either way the groups they
    /// belong to come along (ELM-015), and only what the active pane lets
    /// select (SEL-007).
    pub fn select_all(&mut self) {
        let kind = self.tool.kind.element_kind();
        let pane = self.active_pane;
        let shown: Vec<ElementId> = match pane {
            _ if self.selection_region.is_some() => self.region_members(),
            Some(Pane::Plan(storey)) => crate::views::plan::plan_contents_in(&mut self.doc, storey, None),
            Some(Pane::View3d(_)) => {
                let elements = self.doc.project.elements.values();
                elements
                    .filter(|e| e.kind.descriptor().has_body)
                    .map(|e| e.id)
                    .collect()
            }
            None => self.doc.project.elements.keys().copied().collect(),
        };
        let project = &self.doc.project;
        let ids: Vec<ElementId> = shown
            .into_iter()
            .filter(|id| project.element(*id).is_some_and(|e| kind.is_none_or(|k| e.tag() == k)))
            .filter(|id| self.selectable(*id, pane))
            .collect();
        self.selection = self.expand_groups(&ids, pane).into_iter().collect();
        let count = self.selection.len();
        self.info(tr!(
            "status-selected",
            count = count,
            count_text = self.count_text(count)
        ));
    }
}

#[cfg(test)]
mod tests {
    use archicraft_model::glam::DVec2;
    use archicraft_model::template::default_metric_project;

    use super::*;
    use crate::input::{Effect, InputContext, KeyInput, Modifiers, SnapIndex, SurfaceFrame};
    use crate::region::RegionStoreys;
    use archicraft_geometry::SelectionShape;

    /// EDT-009, EDT-008: once the reshape tool's move ran, a selected part
    /// it moved is replaced by the follow-up part: moving the node at (4, 4)
    /// onto the one at (4, 0) merges them on repair, so the selected node
    /// becomes the merged one, not the node now numbered as it was. A move
    /// that changes nothing ends the tool and leaves the selection.
    #[test]
    fn the_reshape_tool_retargets_the_selected_part() {
        use archicraft_model::samples::FixtureBuilder;
        use archicraft_model::{PartClass, PartRef};

        use crate::input::Outcome;
        use crate::tools::handles::Handle;
        use crate::views::handles::HandleStyle;

        let mut b = FixtureBuilder::new("reshape-retarget");
        let ground = b.storey(0);
        let ring = [(0.0, 0.0), (2.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)].map(|(x, y)| DVec2::new(x, y));
        let slab = b.slab(ground, ring.to_vec(), Vec::new());
        b.commit();
        let mut ws = Workspace::new(Document::new(b.finish(), 100), Preferences::default());
        let node = |index| PartRef::Node { ring: 0, index };
        let start = |ws: &mut Workspace, index: u32| {
            let handle = Handle {
                element: slab,
                part: node(index),
                class: PartClass::Node,
                at: ring[index as usize],
                dir: None,
                style: HandleStyle::Active,
            };
            let tool = ReshapeTool::move_node(&ws.doc.project, ground, &handle, &[slab]).unwrap();
            ws.start_reshape(tool);
        };
        let commit = |ws: &mut Workspace, to: DVec2| {
            let project = ws.doc.project.clone();
            let Outcome::Execute(command) = ws.active_consumer.get_mut(&mut ws.tool).commit(&project, ground, to)
            else {
                panic!("a command")
            };
            ws.finish_reshape(command);
        };

        ws.selection.insert(SelItem::part(slab, node(3)));
        start(&mut ws, 3);
        commit(&mut ws, ring[3]);
        assert_eq!(ws.active_consumer, Consumer::Tool, "nothing moved, the tool ended");
        assert_eq!(
            ws.selection.items().copied().collect::<Vec<_>>(),
            [SelItem::part(slab, node(3))]
        );

        start(&mut ws, 3);
        commit(&mut ws, ring[2]);
        assert_eq!(ws.active_consumer, Consumer::Tool);
        let element = ws.doc.project.element(slab).unwrap();
        let nodes = element
            .kind
            .part_refs()
            .iter()
            .filter(|p| matches!(p, PartRef::Node { .. }))
            .count();
        assert_eq!(nodes, 4, "repair merged the two nodes");
        let selected: Vec<SelItem> = ws.selection.items().copied().collect();
        assert_eq!(selected.len(), 1, "{selected:?}");
        let part = selected[0].part.unwrap();
        assert_eq!(
            element.kind.part_anchor(&part),
            Some(ring[2]),
            "the merged node: {part:?}"
        );
    }

    /// UND-003: switching to the slab tool with three pending chain points
    /// keeps the chain: its two walls are created as one undo step.
    #[test]
    fn switching_tool_commits_an_open_wall_chain() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.select_tool(ToolKind::Wall);
        let storey = ws.active_storey;
        for p in [(0.0, 0.0), (5.0, 0.0), (5.0, 4.0)] {
            let outcome = ws.tool.commit(&ws.doc.project, storey, DVec2::new(p.0, p.1));
            assert_eq!(outcome, crate::input::Outcome::Continue);
        }
        ws.select_tool(ToolKind::Slab);
        assert_eq!(ws.tool.kind, ToolKind::Slab);
        assert!(!ws.tool.is_drawing());
        let walls = ws
            .doc
            .project
            .elements
            .values()
            .filter(|e| e.as_wall().is_some())
            .count();
        assert_eq!(walls, 2);
        ws.undo();
        assert!(ws.doc.project.elements.is_empty(), "the chain is one undo step");
    }

    /// Adds a wall per `y`, locked or not, and returns their ids.
    fn add_walls(ws: &mut Workspace, ys: impl IntoIterator<Item = u32>, locked: bool) -> Vec<ElementId> {
        let storey = ws.active_storey;
        let walls: Vec<_> = ys
            .into_iter()
            .map(|nth| {
                let y = f64::from(nth);
                let mut wall = ws
                    .doc
                    .project
                    .new_wall(storey, DVec2::new(0.0, y), DVec2::new(4.0, y), nth);
                wall.locked = locked;
                wall
            })
            .collect();
        let ids = walls.iter().map(|w| w.id).collect();
        assert!(ws.execute(Command::AddElements(walls)));
        ids
    }

    fn status_text(ws: &Workspace) -> &str {
        &ws.status.as_ref().unwrap().text
    }

    /// NFR-L10N-001, NFR-L10N-004: Select all reports its count in the
    /// status line as a Fluent plural, not as “element(s)”, with the number
    /// in the user's number format (here with digit grouping).
    #[test]
    fn select_all_reports_the_count_as_a_plural() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        add_walls(&mut ws, [0], false);
        ws.select_all();
        assert_eq!(status_text(&ws), "1 element selected");
        add_walls(&mut ws, 1..3, false);
        ws.select_all();
        assert_eq!(status_text(&ws), "3 elements selected");
        add_walls(&mut ws, 3..1500, false);
        ws.prefs.digit_grouping = true;
        ws.select_all();
        let count = ws.prefs.number_format().format_decimal(1500.0, 0);
        assert_ne!(count, "1500", "the number format groups digits");
        assert_eq!(status_text(&ws), format!("{count} elements selected"));
    }

    /// NFR-L10N-001: deleting a selection with locked elements reports the
    /// ones left as a Fluent plural, and a selection of locked elements only
    /// says so.
    #[test]
    fn deleting_reports_the_locked_elements_left_as_a_plural() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        for (base, locked) in [(0, 1), (10, 3)] {
            let mut ids = add_walls(&mut ws, [base], false);
            ids.extend(add_walls(&mut ws, base + 1..=base + locked, true));
            ws.selection = ids.into_iter().collect();
            ws.delete_selection();
            let expected = if locked == 1 {
                "1 locked element was not deleted. "
            } else {
                "3 locked elements were not deleted. "
            };
            assert!(status_text(&ws).starts_with(expected), "{}", status_text(&ws));
            assert_eq!(
                status_text(&ws).matches(" is locked.").count(),
                locked as usize,
                "each is named"
            );
        }
        ws.selection = ws.doc.project.elements.keys().copied().collect();
        ws.delete_selection();
        assert_eq!(status_text(&ws), "The selected elements are locked.");
    }

    /// A view filter that hides slabs, as a 3D view restricted by kind
    /// would (VIEW-041).
    #[derive(Debug)]
    struct NoSlabs;

    impl ViewFilter for NoSlabs {
        fn accepts(&self, element: &Element, _: &archicraft_model::Project) -> bool {
            element.as_slab().is_none()
        }

        fn generation(&self) -> u64 {
            1
        }
    }

    /// A wall along y = 0 from x = 0 to 4 on a 6 m x 4 m slab from (-1, -2),
    /// both on the ground storey; returns (wall, slab).
    fn wall_on_slab(ws: &mut Workspace) -> (ElementId, ElementId) {
        let [wall] = add_walls(ws, [0], false)[..] else {
            unreachable!()
        };
        let outline = vec![
            DVec2::new(-1.0, -2.0),
            DVec2::new(5.0, -2.0),
            DVec2::new(5.0, 2.0),
            DVec2::new(-1.0, 2.0),
        ];
        let slab = ws.doc.project.new_slab(ws.active_storey, outline, Vec::new(), 0);
        let id = slab.id;
        assert!(ws.execute(Command::AddElements(vec![slab])));
        (wall, id)
    }

    /// What a click at `world` in the plan of `storey` picks.
    fn plan_pick(ws: &mut Workspace, storey: StoreyId, world: DVec2) -> Vec<ElementId> {
        let plan = ws.doc.plan(storey);
        let tolerance = archicraft_geometry::plan::PickTolerance { line: 0.05, node: 0.05 };
        let mode = archicraft_geometry::plan::PickMode::BodiesEdgesNodes;
        crate::views::plan::pick(ws, &plan, (&[], &[]), (world, egui::Pos2::ZERO), tolerance, mode)
    }

    /// What a ray straight down onto `(x, y)` picks in the 3D view `view`.
    fn pick_3d(ws: &mut Workspace, view: ViewId, x: f64, y: f64) -> Option<ElementId> {
        let geometry = ws.doc.geometry();
        let origin = archicraft_model::glam::DVec3::new(x, y, 50.0);
        crate::views::view3d::pick_in(ws, view, &geometry, origin, -archicraft_model::glam::DVec3::Z).map(|(id, _)| id)
    }

    /// SEL-007: a view filter that rejects slabs keeps them from plan
    /// picking, 3D picking, clicks, area selection and Select all in its own
    /// pane, while another pane still selects them.
    #[test]
    fn a_view_filter_keeps_its_pane_from_selecting_what_it_hides() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (wall, slab) = wall_on_slab(&mut ws);
        let storey = ws.active_storey;
        let plan = Pane::Plan(storey);
        let (filtered_3d, open_3d) = (ViewId::new(), ViewId::new());
        // The slab's east edge, away from the wall.
        let edge = DVec2::new(5.0, 0.0);
        assert_eq!(
            plan_pick(&mut ws, storey, edge),
            [slab],
            "without a filter the plan picks the slab"
        );

        ws.set_view_filter(plan, Arc::new(NoSlabs));
        ws.set_view_filter(Pane::View3d(filtered_3d), Arc::new(NoSlabs));
        assert!(
            plan_pick(&mut ws, storey, edge).is_empty(),
            "the plan's filter hides the slab"
        );
        assert_eq!(plan_pick(&mut ws, storey, DVec2::new(2.0, 0.0)), [wall]);
        // Inside the slab, away from the wall: the filtered view's ray
        // passes the slab, the other view's hits it.
        assert_eq!(pick_3d(&mut ws, filtered_3d, 2.0, 1.0), None);
        assert_eq!(pick_3d(&mut ws, open_3d, 2.0, 1.0), Some(slab));
        assert_eq!(pick_3d(&mut ws, filtered_3d, 2.0, 0.0), Some(wall));

        let slab_element = ws.doc.project.element(slab).unwrap().clone();
        assert!(!ws.is_selectable(&slab_element, plan));
        assert!(ws.is_selectable(&slab_element, Pane::View3d(open_3d)));
        ws.click_select(plan, Some(slab), false);
        assert!(
            ws.selection.is_empty(),
            "a click in the filtered pane does not select the slab"
        );
        ws.select_area(plan, &[wall, slab], false);
        assert_eq!(ws.selection.elements(), [wall]);

        ws.active_pane = Some(plan);
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall]);
        ws.active_pane = Some(Pane::View3d(filtered_3d));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall]);
        ws.active_pane = Some(Pane::View3d(open_3d));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall, slab]);
        ws.click_select(Pane::View3d(open_3d), Some(slab), false);
        assert_eq!(ws.selection.elements(), [slab]);

        // Hidden only in some panes, the slab stays selected (SEL-007).
        ws.prune_selection();
        assert_eq!(ws.selection.elements(), [slab]);
    }

    /// Adds `element` and returns its id.
    fn add(ws: &mut Workspace, element: Element) -> ElementId {
        let id = element.id;
        assert!(ws.execute(Command::AddElements(vec![element])));
        id
    }

    /// The storey above the ground storey of the default project.
    fn upper_storey(ws: &Workspace) -> StoreyId {
        let ground = ws.doc.project.storeys.ground();
        ws.doc
            .project
            .storeys
            .iter()
            .map(|s| s.id)
            .find(|&s| s != ground)
            .unwrap()
    }

    /// On the ground storey: a wall on a slab, a column, a space and a text;
    /// on the upper storey a wall. Returns the ground storey's elements in
    /// model order, then the upper wall.
    fn every_kind(ws: &mut Workspace) -> (Vec<ElementId>, ElementId) {
        let (wall, slab) = wall_on_slab(ws);
        let ground = ws.active_storey;
        let p = &ws.doc.project;
        let column = p.new_column(ground, DVec2::new(8.0, 0.0), 0.0, 0);
        let square = vec![
            DVec2::new(10.0, -2.0),
            DVec2::new(14.0, -2.0),
            DVec2::new(14.0, 2.0),
            DVec2::new(10.0, 2.0),
        ];
        let space = p.new_space(ground, square, Vec::new(), 0);
        let text = p.new_text(ground, DVec2::new(5.0, 1.0), "Hall", 0);
        let upper = upper_storey(ws);
        let upper_wall = ws
            .doc
            .project
            .new_wall(upper, DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), 0);
        let ground_ids = vec![wall, slab, add(ws, column), add(ws, space), add(ws, text)];
        (ground_ids, add(ws, upper_wall))
    }

    /// SEL-004: with the wall tool, Select all in a plan pane selects the
    /// walls that pane's plan draws: not the slab, column, space or text
    /// beside them, nor the wall of another storey's plan.
    #[test]
    fn select_all_with_the_wall_tool_takes_the_walls_of_the_active_plan() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (ground_ids, upper_wall) = every_kind(&mut ws);
        let ground = ws.active_storey;
        ws.select_tool(ToolKind::Wall);
        ws.active_pane = Some(Pane::Plan(ground));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [ground_ids[0]]);
        ws.active_pane = Some(Pane::Plan(upper_storey(&ws)));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [upper_wall]);
    }

    /// SEL-004: with the selection tool, Select all in a plan pane selects
    /// every kind its plan shows, the text included, and nothing of another
    /// storey; a 3D pane selects every element it draws, all but the text.
    #[test]
    fn select_all_with_the_select_tool_takes_every_kind_of_the_active_view() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (ground_ids, upper_wall) = every_kind(&mut ws);
        ws.select_tool(ToolKind::Select);
        ws.active_pane = Some(Pane::Plan(ws.active_storey));
        ws.select_all();
        assert_eq!(ws.selected_ids(), ground_ids);
        ws.active_pane = Some(Pane::View3d(ViewId::new()));
        ws.select_all();
        let mut drawn = ground_ids[..4].to_vec();
        drawn.push(upper_wall);
        assert_eq!(ws.selected_ids(), drawn);
        ws.select_tool(ToolKind::Text);
        ws.select_all();
        assert!(ws.selection.is_empty(), "the 3D view draws no texts");
    }

    /// SEL-004, SEL-005: a selection region limits Select all to the
    /// elements partially inside it, a text by its anchor, on its storey,
    /// whichever pane is active, or on every storey when it covers all; the
    /// active tool's kind still applies, and without the region the plan's
    /// whole content is selected again.
    #[test]
    fn a_selection_region_limits_select_all() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (ground_ids, upper_wall) = every_kind(&mut ws);
        let [wall, slab, _column, _space, text] = ground_ids[..] else {
            unreachable!()
        };
        let ground = ws.active_storey;
        // Across the wall's east end and the slab's east edge, around the
        // text's anchor at (5, 1), short of the column at x = 8.
        ws.selection_region = Some(SelectionRegion {
            shape: SelectionShape::Rect(DVec2::new(3.0, -1.0), DVec2::new(6.0, 1.5)),
            storey: ground,
            storeys: RegionStoreys::Current,
        });
        ws.active_pane = Some(Pane::Plan(upper_storey(&ws)));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall, slab, text]);
        ws.select_tool(ToolKind::Wall);
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall]);

        ws.selection_region.as_mut().unwrap().storeys = RegionStoreys::All;
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall, upper_wall]);
        ws.select_tool(ToolKind::Select);
        ws.active_pane = Some(Pane::View3d(ViewId::new()));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall, slab, text, upper_wall]);

        // A polygon away from everything selects nothing.
        ws.selection_region.as_mut().unwrap().shape = SelectionShape::Polygon(vec![
            DVec2::new(20.0, 20.0),
            DVec2::new(22.0, 20.0),
            DVec2::new(21.0, 22.0),
        ]);
        ws.select_all();
        assert!(ws.selection.is_empty());
        assert_eq!(status_text(&ws), "0 elements selected");

        ws.selection_region = None;
        ws.active_pane = Some(Pane::Plan(ground));
        ws.select_all();
        assert_eq!(ws.selected_ids(), ground_ids);
    }

    /// SEL-004, SEL-007: a pane's view filter keeps applying within a
    /// selection region: a plan or 3D pane that hides slabs never selects
    /// the slab the region covers.
    #[test]
    fn select_all_in_a_region_keeps_the_view_filter() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (wall, slab) = wall_on_slab(&mut ws);
        let ground = ws.active_storey;
        let filtered_3d = Pane::View3d(ViewId::new());
        ws.set_view_filter(Pane::Plan(ground), Arc::new(NoSlabs));
        ws.set_view_filter(filtered_3d, Arc::new(NoSlabs));
        ws.selection_region = Some(SelectionRegion {
            shape: SelectionShape::Rect(DVec2::new(-5.0, -5.0), DVec2::new(10.0, 5.0)),
            storey: ground,
            storeys: RegionStoreys::All,
        });
        for pane in [Pane::Plan(ground), filtered_3d] {
            ws.active_pane = Some(pane);
            ws.select_all();
            assert_eq!(ws.selected_ids(), [wall], "{pane:?}");
        }
        ws.active_pane = Some(Pane::View3d(ViewId::new()));
        ws.select_all();
        assert_eq!(ws.selected_ids(), [wall, slab]);
    }

    /// SEL-007: an element whose layer is hidden is dropped from the
    /// selection, parts included, once the layer change ran; one on a
    /// visible layer stays.
    #[test]
    fn an_element_on_a_hidden_layer_is_pruned_from_the_selection() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let (wall, slab) = wall_on_slab(&mut ws);
        let mut layer = archicraft_model::Layer::new("Hidden");
        let layer_id = layer.id;
        assert!(ws.execute(Command::AddLayer(layer.clone())));
        let mut moved = ws.doc.project.element(wall).unwrap().clone();
        moved.layer = layer_id;
        assert!(ws.execute(Command::UpdateElements(vec![moved])));
        ws.selection = [wall, slab].into_iter().collect();
        ws.selection.insert(archicraft_model::SelItem::part(
            wall,
            archicraft_model::PartRef::Node { ring: 0, index: 0 },
        ));

        layer.visible = false;
        assert!(ws.execute(Command::UpdateLayer(layer)));
        ws.prune_selection();
        assert_eq!(ws.selection.elements(), [slab]);
        assert_eq!(ws.selection.len(), 1, "the wall's part went with it");
        let wall_element = ws.doc.project.element(wall).unwrap().clone();
        assert!(!ws.is_selectable(&wall_element, Pane::Plan(ws.active_storey)));
    }

    /// SEL-007, ELM-013: a locked element is selectable, but not editable:
    /// Delete leaves it and says why.
    #[test]
    fn a_locked_element_is_selectable_but_not_editable() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let [locked] = add_walls(&mut ws, [0], true)[..] else {
            unreachable!()
        };
        let pane = Pane::Plan(ws.active_storey);
        let element = ws.doc.project.element(locked).unwrap().clone();
        assert!(ws.is_selectable(&element, pane));
        ws.click_select(pane, Some(locked), false);
        assert_eq!(ws.selection.elements(), [locked]);
        let (editable, reasons) = ws.editable_subset(&[locked]);
        assert!(editable.is_empty());
        assert_eq!(reasons, [format!("{} is locked.", element.name)]);
        ws.delete_selection();
        assert!(ws.doc.project.element(locked).is_some());
        assert_eq!(status_text(&ws), "The selected elements are locked.");
    }

    /// ELM-013, SEL-007: editable_subset splits a mixed selection into the
    /// editable elements, in the given order, and one reason per locked
    /// element naming it: locked itself or on a locked layer.
    #[test]
    fn editable_subset_splits_a_mixed_selection_and_names_the_locked() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let free = add_walls(&mut ws, [0, 1], false);
        let locked = add_walls(&mut ws, [2], true);
        let on_locked_layer = add_walls(&mut ws, [3], false);
        let mut layer = archicraft_model::Layer::new("Frozen");
        layer.locked = true;
        assert!(ws.execute(Command::AddLayer(layer.clone())));
        let mut moved = ws.doc.project.element(on_locked_layer[0]).unwrap().clone();
        moved.layer = layer.id;
        assert!(ws.execute(Command::UpdateElements(vec![moved])));
        let name = |id: ElementId| ws.doc.project.element(id).unwrap().name.clone();

        let ids = [free[1], locked[0], free[0], on_locked_layer[0], ElementId::new()];
        let (editable, reasons) = ws.editable_subset(&ids);
        assert_eq!(editable, [free[1], free[0]]);
        assert_eq!(
            reasons,
            [
                format!("{} is locked.", name(locked[0])),
                format!("{} is on the locked layer “Frozen”.", name(on_locked_layer[0])),
            ]
        );
    }

    /// SEL-002: the workspace rung of the Esc ladder clears the selection
    /// and reports whether there was one; it is no undo step.
    #[test]
    fn clearing_the_selection_is_no_undo_step() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        let mut ids = add_walls(&mut ws, [0], false);
        ids.extend(add_walls(&mut ws, [1], false));
        let revision = ws.doc.project.revision;
        ws.selection = ids.into_iter().collect();
        assert!(ws.clear_selection());
        assert!(!ws.clear_selection());
        assert_eq!(ws.doc.project.revision, revision);
        ws.undo();
        assert_eq!(
            ws.doc.project.elements.len(),
            1,
            "undo took back the last wall, not the selection"
        );
    }

    /// UND-003: a chain whose command the project rejects keeps its pending
    /// points: here its storey was deleted meanwhile, so the walls have no
    /// home storey. Neither ending the chain nor switching the tool loses
    /// the points; the status line names the error.
    #[test]
    fn a_rejected_chain_keeps_its_pending_points() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.select_tool(ToolKind::Wall);
        let ground = ws.doc.project.storeys.ground();
        let upper = ws
            .doc
            .project
            .storeys
            .iter()
            .map(|s| s.id)
            .find(|&s| s != ground)
            .unwrap();
        let points = [DVec2::ZERO, DVec2::new(5.0, 0.0), DVec2::new(5.0, 4.0)];
        for p in points {
            assert_eq!(
                ws.tool.commit(&ws.doc.project, upper, p),
                crate::input::Outcome::Continue
            );
        }
        assert!(ws.execute(Command::DeleteStorey {
            storey: upper,
            elements: archicraft_model::command::StoreyElements::Delete,
        }));
        let revision = ws.doc.project.revision;

        assert!(!ws.end_chain(), "the chain did not end");
        assert_eq!(ws.tool.points, points);
        assert_eq!(ws.tool.storey, Some(upper));
        assert!(matches!(ws.status, Some(Status { error: true, .. })), "{:?}", ws.status);

        ws.select_tool(ToolKind::Slab);
        assert_eq!(ws.tool.kind, ToolKind::Wall, "the tool waits for the chain");
        assert_eq!(ws.tool.points, points);
        assert_eq!(ws.doc.project.revision, revision);
    }

    /// ANN-007: a text whose command the project rejects keeps its editor
    /// open with the typed content, taking the keyboard again: here its
    /// storey was deleted meanwhile. Neither committing, switching the tool
    /// nor editing another text loses the content; the status line names the
    /// error. Once the content is blank, the commit creates nothing and the
    /// editor closes.
    #[test]
    fn a_rejected_text_keeps_its_editor_open() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.select_tool(ToolKind::Text);
        let ground = ws.doc.project.storeys.ground();
        let upper = ws
            .doc
            .project
            .storeys
            .iter()
            .map(|s| s.id)
            .find(|&s| s != ground)
            .unwrap();
        let other = ws.doc.project.new_text(ground, DVec2::ZERO, "Other", 0);
        let other_id = other.id;
        assert!(ws.execute(Command::AddElements(vec![other])));
        let anchor = DVec2::new(2.0, 3.0);
        assert_eq!(
            ws.tool.commit(&ws.doc.project, upper, anchor),
            crate::input::Outcome::Continue
        );
        let editor = ws.tool.editor.as_mut().expect("the click opens the editor");
        editor.content = "Landing".into();
        editor.wants_focus = false;
        assert!(ws.execute(Command::DeleteStorey {
            storey: upper,
            elements: archicraft_model::command::StoreyElements::Delete,
        }));
        let revision = ws.doc.project.revision;

        assert!(!ws.commit_text_editor(), "the editor did not close");
        let editor = ws.tool.editor.as_ref().expect("the editor stays open");
        assert_eq!(editor.content, "Landing");
        assert_eq!(editor.storey(), upper);
        assert!(editor.wants_focus, "the editor takes the keyboard again");
        assert!(matches!(ws.status, Some(Status { error: true, .. })), "{:?}", ws.status);

        ws.select_tool(ToolKind::Select);
        assert_eq!(ws.tool.kind, ToolKind::Text, "the tool waits for the text");
        ws.edit_text(other_id);
        let editor = ws.tool.editor.as_ref().expect("the editor stays open");
        assert_eq!(editor.content, "Landing", "the other text waits too");
        assert_eq!(ws.doc.project.revision, revision);

        ws.tool.editor.as_mut().unwrap().content.clear();
        assert!(ws.commit_text_editor(), "blank content closes the editor");
        assert_eq!(ws.tool.editor, None);
        assert_eq!(ws.doc.project.revision, revision, "and creates nothing");
    }

    /// Feeds `key` to the workspace's consumer, as a plan view does, with
    /// the cursor at (20, 0).
    fn key(ws: &mut Workspace, key: KeyInput) -> Effect {
        key_at(ws, key, DVec2::new(20.0, 0.0))
    }

    /// Feeds `key` with the cursor at `cursor`.
    fn key_at(ws: &mut Workspace, key: KeyInput, cursor: DVec2) -> Effect {
        feed(ws, Feed::Key(key), cursor, &SnapIndex::default())
    }

    /// What [`feed`] gives point input.
    enum Feed {
        Key(KeyInput),
        Click,
    }

    /// Feeds a key or a click to the workspace's consumer with the cursor at
    /// `cursor` and the snap targets `targets`, as a plan view does.
    fn feed(ws: &mut Workspace, event: Feed, cursor: DVec2, targets: &SnapIndex) -> Effect {
        let units = ws.doc.project.settings.units.clone();
        let nf = ws.prefs.number_format();
        let consumer = ws.active_consumer.get(&ws.tool);
        let step = consumer.step();
        let ctx = InputContext {
            project: &ws.doc.project,
            storey: ws.active_storey,
            targets,
            pending: &[],
            previous: consumer.reference_point(),
            guides: &[],
            selection: &[],
            input: crate::input::InputSettings::default(),
            expects: step.as_ref().map_or(crate::input::Expect::Point, |s| s.expects),
            tracker: step.map_or(crate::input::TrackerMode::Relative, |s| s.tracker),
            tracker_xyz: false,
            radius: 0.1,
            drag_threshold: 0.06,
            units: &units,
            number_format: &nf,
            angle_increment_deg: 45.0,
            constraint_reference: crate::input::ConstraintReference::XAxis,
            frame_rotation: 0.0,
            snap_step: 0.0,
            frame: SurfaceFrame::plan(0.0),
            user_origin: ws.frames.user_origin,
            marked: None,
        };
        ws.input.resolve(cursor, Modifiers::default(), &ctx);
        let consumer = ws.active_consumer.get_mut(&mut ws.tool);
        let effect = match event {
            Feed::Key(key) => ws.input.key(key, consumer, &ctx),
            Feed::Click => ws.input.click(cursor, Modifiers::default(), consumer, &ctx),
        };
        ws.settle_consumer();
        effect
    }

    /// INP-014: placing the user origin through the workspace suspends the
    /// wall tool, takes the origin (10, 10) and the typed angle 90, sets the
    /// frame and goes back to the tool; the project revision does not change
    /// and there is no undo step. A second origin is typed from the first;
    /// Enter on its second step keeps rotation 0. Reset restores the default
    /// frame, the project origin.
    #[test]
    fn placing_the_user_origin_changes_no_model() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.select_tool(ToolKind::Wall);
        let revision = ws.doc.project.revision;
        ws.place_user_origin();
        assert!(ws.takes_points());
        assert!(matches!(ws.active_consumer, Consumer::UserOrigin(_)));
        for k in ["10", "\t", "10", "\n", "90", "\n"] {
            let k = match k {
                "\t" => KeyInput::Tab,
                "\n" => KeyInput::Enter,
                text => KeyInput::Text(text.into()),
            };
            assert_eq!(key(&mut ws, k), Effect::None);
        }
        assert_eq!(ws.active_consumer, Consumer::Tool);
        assert_eq!(ws.tool.kind, ToolKind::Wall);
        let frame = ws.frames.user_origin;
        assert_eq!(frame.origin, DVec2::new(10.0, 10.0));
        assert!((frame.rotation - 90f64.to_radians()).abs() < 1e-12);
        assert_eq!(ws.doc.project.revision, revision);
        assert!(!ws.doc.history.can_undo());

        ws.place_user_origin();
        for k in [KeyInput::Text("3".into()), KeyInput::Tab, KeyInput::Text("4".into())] {
            key(&mut ws, k);
        }
        key(&mut ws, KeyInput::Enter);
        assert_eq!(key(&mut ws, KeyInput::Enter), Effect::None, "Enter keeps rotation 0");
        // The new origin was typed from the user origin placed before: (3, 4)
        // along its axes rotated by 90° from (10, 10).
        let frame = ws.frames.user_origin;
        assert!(frame.origin.distance(DVec2::new(6.0, 13.0)) < 1e-12, "{frame:?}");
        assert_eq!(frame.rotation, 0.0);

        ws.reset_user_origin();
        assert_eq!(ws.frames.user_origin, Frame2d::default());
        assert_eq!(ws.doc.project.revision, revision);

        ws.frames.user_origin.origin = DVec2::ONE;
        ws.replace_document(Document::new(default_metric_project(), 100));
        assert_eq!(ws.frames, InputFrames::default(), "session state");
    }

    /// INP-014: a typed angle on the second step sets the rotation also with
    /// the cursor on the origin, where the cursor gives no distance.
    #[test]
    fn a_typed_angle_with_the_cursor_on_the_origin() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.place_user_origin();
        let origin = DVec2::new(2.0, 3.0);
        for k in [
            KeyInput::Text("2".into()),
            KeyInput::Tab,
            KeyInput::Text("3".into()),
            KeyInput::Enter,
        ] {
            key_at(&mut ws, k, origin);
        }
        assert!(matches!(ws.active_consumer, Consumer::UserOrigin(_)));
        for k in [KeyInput::Text("30".into()), KeyInput::Enter] {
            assert_eq!(key_at(&mut ws, k, origin), Effect::None);
        }
        assert_eq!(ws.active_consumer, Consumer::Tool);
        let frame = ws.frames.user_origin;
        assert_eq!(frame.origin, origin);
        assert!((frame.rotation - 30f64.to_radians()).abs() < 1e-12, "{frame:?}");
    }

    /// INP-003, INP-014: Esc with nothing to cancel ends placing the user
    /// origin, as the plan's Esc ladder does; switching tools and cancelling
    /// the input end it too.
    #[test]
    fn placing_the_user_origin_can_be_left() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.place_user_origin();
        assert_eq!(key(&mut ws, KeyInput::Escape), Effect::NothingToCancel);
        ws.end_consumer();
        assert_eq!(ws.active_consumer, Consumer::Tool);
        ws.place_user_origin();
        ws.select_tool(ToolKind::Slab);
        assert_eq!(ws.active_consumer, Consumer::Tool);
        assert_eq!(ws.tool.kind, ToolKind::Slab);
        ws.place_user_origin();
        ws.reset_input();
        assert_eq!(ws.active_consumer, Consumer::Tool, "Cancel input ends it");
    }

    /// MEA-001: the measure tool creates no model element. After 50
    /// measurements of each mode, each one there after its three clicks,
    /// finished by Enter, by the angle's third point and cleared by Esc, the
    /// project revision and the undo count are unchanged and no effect asked
    /// to run a command.
    #[test]
    fn measuring_changes_no_model() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        add_walls(&mut ws, [0], false);
        let (revision, undo) = (ws.doc.project.revision, ws.doc.history.undo_len());
        ws.select_tool(ToolKind::Measure);
        let targets = ws.snap_index(ws.active_storey);
        for i in 0..50 {
            let x = f64::from(i);
            for mode in crate::tools::MeasureMode::ALL {
                ws.tool.measure.set_mode(mode);
                let mut effects = Vec::new();
                for p in [(x, 10.0), (x + 3.0, 14.0), (x + 3.0, 20.0)] {
                    effects.push(feed(&mut ws, Feed::Click, DVec2::new(p.0, p.1), &targets));
                }
                assert!(ws.tool.measure.measurement().is_some(), "the clicks reach the tool");
                for key in [KeyInput::Enter, KeyInput::Escape] {
                    effects.push(feed(&mut ws, Feed::Key(key), DVec2::new(x, 30.0), &targets));
                }
                assert!(effects.iter().all(|e| *e == Effect::None), "{effects:?}");
            }
        }
        assert_eq!(ws.tool.kind, ToolKind::Measure);
        assert_eq!(ws.doc.project.revision, revision);
        assert_eq!(ws.doc.history.undo_len(), undo);
    }

    /// MEA-001, INP-001: measure points snap to the nodes of a wall typed
    /// 4.25 m long through the shared point input: clicks near its ends
    /// measure 4.25 m within 1e-9.
    #[test]
    fn measure_points_snap_to_wall_nodes() {
        let mut ws = Workspace::new(Document::new(default_metric_project(), 100), Preferences::default());
        ws.select_tool(ToolKind::Wall);
        let none = SnapIndex::default();
        let start = DVec2::new(1.0, 2.0);
        assert_eq!(feed(&mut ws, Feed::Click, start, &none), Effect::None);
        // The decimal separator of the number format in effect.
        let typed = format!("4{}25", ws.prefs.number_format().decimal_separator);
        for key in [KeyInput::Text(typed), KeyInput::Enter] {
            assert_eq!(key_at(&mut ws, key, DVec2::new(20.0, 2.0)), Effect::None);
        }
        let Effect::Execute(command) = key_at(&mut ws, KeyInput::Enter, DVec2::new(20.0, 2.0)) else {
            panic!("Enter ends the chain")
        };
        assert!(ws.execute(command));
        let wall = ws
            .doc
            .project
            .elements
            .values()
            .next()
            .unwrap()
            .as_wall()
            .unwrap()
            .clone();
        assert!((wall.start.distance(wall.end) - 4.25).abs() < 1e-12, "{wall:?}");

        ws.select_tool(ToolKind::Measure);
        let targets = ws.snap_index(ws.active_storey);
        let near = DVec2::new(0.03, -0.02);
        for p in [wall.start + near, wall.end - near] {
            assert_eq!(feed(&mut ws, Feed::Click, p, &targets), Effect::None);
        }
        assert_eq!(ws.tool.measure.points(), [wall.start, wall.end], "snapped to the nodes");
        let Some(crate::tools::Measurement::Distance { total, .. }) = ws.tool.measure.measurement() else {
            panic!("two points measure a distance")
        };
        assert!((total - 4.25).abs() < 1e-9, "{total}");
    }
}
