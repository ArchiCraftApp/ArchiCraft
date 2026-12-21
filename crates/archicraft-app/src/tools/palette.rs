//! The contextual edit palette of part handles (EDT-008, SLB-008, WAL-033,
//! NFR-USE-002).
//!
//! A click on a handle of a selected element in a plan view opens a palette
//! beside the handle, before element picking: the commands of the part's
//! class ([`PartClass`]: node, edge, wall end, wall face, wall body) and
//! then the whole-element transforms Move, Rotate, Mirror and Elevate. The
//! table depends on the class only, so every polygon-based kind gets the
//! same palette, holes the same as their outline (SLB-003). Entries whose
//! tool arrives later are listed but disabled, with a tooltip naming it;
//! Curve edge and Fillet corner report that curved geometry arrives later;
//! Straighten edge is enabled on a curved edge only. Delete node runs at
//! once as one [`Command::Reshape`]; Move node and Move endpoint start the
//! [`ReshapeTool`] on the part (EDT-009).
//!
//! The palette highlights the command used last on that kind and class,
//! kept in the preferences ([`Preferences::palette_last`]), or else its
//! first enabled entry. The arrow keys move the highlight over the enabled
//! entries, Enter runs it and Esc closes the palette; a click elsewhere in
//! the view, running a command or any change of the model, an undo or a
//! redo included, closes it too. A locked element's handle shows why it
//! cannot be edited instead (ELM-013).
//!
//! A press-drag on a handle runs a command without the palette ([`drag`],
//! EDT-009): the one used last on the part if it takes a drag, otherwise
//! the part's first command that does.
//!
//! [`Preferences::palette_last`]: crate::persistence::prefs::Preferences::palette_last

use archicraft_model::outline::ReshapeOp;
use archicraft_model::{Command, KindTag, PartClass, StoreyId};
use egui::{Key, Modifiers, Pos2, Ui, vec2};

use super::handles::Handle;
use super::reshape::ReshapeTool;
use crate::tr;
use crate::workspace::{Consumer, Request, Workspace};

/// How far the palette stands off its handle, right and down, in screen
/// points: beside the part, clear of the handle and its hover ring.
const OFFSET: egui::Vec2 = vec2(12.0, 12.0);
/// The narrowest palette entry in screen points, so the entries line up.
const ENTRY_WIDTH: f32 = 150.0;

/// A command of the edit palette (EDT-008).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteCommand {
    MoveNode,
    InsertNode,
    DeleteNode,
    ChamferCorner,
    FilletCorner,
    MoveEdge,
    OffsetEdge,
    OffsetAll,
    CurveEdge,
    StraightenEdge,
    /// Moves a wall's end (WAL-033).
    MoveEndpoint,
    /// Drags a wall's face, which sets its thickness (WAL-033).
    ChangeThickness,
    /// Offsets a wall by its reference line (WAL-033).
    OffsetWall,
    Move,
    Rotate,
    Mirror,
    Elevate,
}

/// The tool that brings a palette entry, while it has not arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Later {
    /// The other interactive outline commands (archicraft-6os3).
    ReshapeCommands,
    /// Dragging wall faces and reference lines (archicraft-az5p).
    WallEditing,
    /// The whole-element transforms (archicraft-aw2o).
    TransformTool,
}

impl Later {
    fn hint(self) -> String {
        match self {
            Later::ReshapeCommands => tr!("tool-palette-later-reshape-commands"),
            Later::WallEditing => tr!("tool-palette-later-wall-editing"),
            Later::TransformTool => tr!("tool-palette-later-transform-tool"),
        }
    }
}

impl PaletteCommand {
    /// The whole-element transforms every palette ends with.
    pub const TRANSFORMS: [PaletteCommand; 4] = [
        PaletteCommand::Move,
        PaletteCommand::Rotate,
        PaletteCommand::Mirror,
        PaletteCommand::Elevate,
    ];

    /// The part commands of `class`, in palette order (EDT-008, WAL-033).
    pub fn of_class(class: PartClass) -> &'static [PaletteCommand] {
        use PaletteCommand as C;
        match class {
            PartClass::Node => &[
                C::MoveNode,
                C::InsertNode,
                C::DeleteNode,
                C::ChamferCorner,
                C::FilletCorner,
            ],
            PartClass::Edge => &[
                C::MoveEdge,
                C::InsertNode,
                C::OffsetEdge,
                C::OffsetAll,
                C::CurveEdge,
                C::StraightenEdge,
            ],
            PartClass::WallEnd => &[C::MoveEndpoint],
            PartClass::WallFace => &[C::ChangeThickness],
            PartClass::WallBody => &[C::OffsetWall],
        }
    }

    /// Every command, for reading a stored code.
    const ALL: [PaletteCommand; 17] = {
        use PaletteCommand as C;
        [
            C::MoveNode,
            C::InsertNode,
            C::DeleteNode,
            C::ChamferCorner,
            C::FilletCorner,
            C::MoveEdge,
            C::OffsetEdge,
            C::OffsetAll,
            C::CurveEdge,
            C::StraightenEdge,
            C::MoveEndpoint,
            C::ChangeThickness,
            C::OffsetWall,
            C::Move,
            C::Rotate,
            C::Mirror,
            C::Elevate,
        ]
    };

    /// The command's stable name in the preferences file.
    pub fn code(self) -> &'static str {
        use PaletteCommand as C;
        match self {
            C::MoveNode => "move-node",
            C::InsertNode => "insert-node",
            C::DeleteNode => "delete-node",
            C::ChamferCorner => "chamfer-corner",
            C::FilletCorner => "fillet-corner",
            C::MoveEdge => "move-edge",
            C::OffsetEdge => "offset-edge",
            C::OffsetAll => "offset-all-edges",
            C::CurveEdge => "curve-edge",
            C::StraightenEdge => "straighten-edge",
            C::MoveEndpoint => "move-endpoint",
            C::ChangeThickness => "change-thickness",
            C::OffsetWall => "offset-wall",
            C::Move => "move",
            C::Rotate => "rotate",
            C::Mirror => "mirror",
            C::Elevate => "elevate",
        }
    }

    /// The command of a stored code; `None` for one this version does not
    /// know.
    pub fn from_code(code: &str) -> Option<PaletteCommand> {
        Self::ALL.into_iter().find(|c| c.code() == code)
    }

    /// The entry's label (NFR-L10N-001).
    pub fn label(self) -> String {
        use PaletteCommand as C;
        match self {
            C::MoveNode => tr!("tool-palette-move-node"),
            C::InsertNode => tr!("tool-palette-insert-node"),
            C::DeleteNode => tr!("tool-palette-delete-node"),
            C::ChamferCorner => tr!("tool-palette-chamfer-corner"),
            C::FilletCorner => tr!("tool-palette-fillet-corner"),
            C::MoveEdge => tr!("tool-palette-move-edge"),
            C::OffsetEdge => tr!("tool-palette-offset-edge"),
            C::OffsetAll => tr!("tool-palette-offset-all-edges"),
            C::CurveEdge => tr!("tool-palette-curve-edge"),
            C::StraightenEdge => tr!("tool-palette-straighten-edge"),
            C::MoveEndpoint => tr!("tool-palette-move-endpoint"),
            C::ChangeThickness => tr!("tool-palette-change-thickness"),
            C::OffsetWall => tr!("tool-palette-offset-wall"),
            C::Move => tr!("tool-palette-move"),
            C::Rotate => tr!("tool-palette-rotate"),
            C::Mirror => tr!("tool-palette-mirror"),
            C::Elevate => tr!("tool-palette-elevate"),
        }
    }

    /// The tool the command arrives with, while it has not arrived.
    fn later(self) -> Option<Later> {
        use PaletteCommand as C;
        match self {
            C::InsertNode | C::ChamferCorner | C::MoveEdge | C::OffsetEdge | C::OffsetAll => {
                Some(Later::ReshapeCommands)
            }
            C::ChangeThickness | C::OffsetWall => Some(Later::WallEditing),
            C::Move | C::Rotate | C::Mirror | C::Elevate => Some(Later::TransformTool),
            C::MoveNode | C::MoveEndpoint | C::DeleteNode | C::FilletCorner | C::CurveEdge | C::StraightenEdge => None,
        }
    }

    /// Whether the command follows the pointer from the part, so that a
    /// press-drag on the part's handle can run it (EDT-009).
    pub fn drags(self) -> bool {
        matches!(self, PaletteCommand::MoveNode | PaletteCommand::MoveEndpoint)
    }
}

/// The key of the command used last on parts of `class` of elements of
/// `kind` in [`Preferences::palette_last`](crate::persistence::prefs::Preferences::palette_last),
/// for example `slab.node`.
pub fn last_used_key(kind: KindTag, class: PartClass) -> String {
    let class = match class {
        PartClass::Node => "node",
        PartClass::WallEnd => "wall-end",
        PartClass::Edge => "edge",
        PartClass::WallFace => "wall-face",
        PartClass::WallBody => "wall-body",
    };
    format!("{}.{class}", kind.descriptor().code)
}

/// One entry of the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub command: PaletteCommand,
    pub enabled: bool,
    /// Why a disabled entry is disabled: the tool it arrives with, or that
    /// the edge is straight already. Shown as its tooltip.
    pub hint: Option<String>,
}

/// What the palette shows.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteContent {
    /// The commands of the part, with the index of the highlighted one
    /// among `entries`.
    Commands {
        entries: Vec<Entry>,
        highlighted: Option<usize>,
    },
    /// Why the element cannot be edited (ELM-013).
    Locked { reason: String },
}

/// The open edit palette of a handle (EDT-008).
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    /// The storey whose plan shows it.
    pub storey: StoreyId,
    /// The handle it was opened on.
    pub handle: Handle,
    /// The kind of the handle's element.
    pub kind: KindTag,
    /// The project's revision when it opened. Any change of the model
    /// closes it: an undo or a redo may renumber the ring, so that the
    /// handle's part would name another node or edge than the one it is
    /// shown beside.
    pub revision: u64,
    pub content: PaletteContent,
}

impl Palette {
    /// The palette of `handle` in the plan of `storey`: the lock reason of a
    /// locked element, otherwise the part's commands and the transforms,
    /// with the last-used command or else the first enabled one
    /// highlighted. `None` when the element is gone.
    pub fn open(ws: &Workspace, storey: StoreyId, handle: Handle) -> Option<Palette> {
        let project = &ws.doc.project;
        let element = project.element(handle.element)?;
        let kind = element.kind.tag();
        let revision = project.revision;
        if let Some(reason) = project.edit_lock_reason(element) {
            return Some(Palette {
                storey,
                handle,
                kind,
                revision,
                content: PaletteContent::Locked {
                    reason: ws.render(&reason),
                },
            });
        }
        // Every edge is straight until outlines take arc edges
        // (EdgeShape::Line only; archicraft-t3q), so this guess, an edge with
        // more than its two ends, finds none: the palette's curve commands
        // (archicraft-pd5) are to ask the edge's EdgeShape instead.
        let curved = element.kind.part_outline(&handle.part).is_some_and(|p| p.len() > 2);
        let entries: Vec<Entry> = PaletteCommand::of_class(handle.class)
            .iter()
            .chain(&PaletteCommand::TRANSFORMS)
            .map(|&command| {
                let (enabled, hint) = match command.later() {
                    Some(later) => (false, Some(later.hint())),
                    None if command == PaletteCommand::StraightenEdge && !curved => {
                        (false, Some(tr!("tool-palette-edge-straight")))
                    }
                    None => (true, None),
                };
                Entry { command, enabled, hint }
            })
            .collect();
        let last = ws
            .prefs
            .palette_last
            .get(&last_used_key(kind, handle.class))
            .and_then(|code| PaletteCommand::from_code(code));
        let highlighted = last
            .and_then(|last| entries.iter().position(|e| e.enabled && e.command == last))
            .or_else(|| entries.iter().position(|e| e.enabled));
        Some(Palette {
            storey,
            handle,
            kind,
            revision,
            content: PaletteContent::Commands { entries, highlighted },
        })
    }

    /// The highlighted command, which Enter runs.
    pub fn highlighted(&self) -> Option<PaletteCommand> {
        match &self.content {
            PaletteContent::Commands {
                entries,
                highlighted: Some(i),
            } => entries.get(*i).map(|e| e.command),
            _ => None,
        }
    }

    /// Moves the highlight `forward` or back to the next enabled entry,
    /// wrapping around.
    pub fn step(&mut self, forward: bool) {
        let PaletteContent::Commands { entries, highlighted } = &mut self.content else {
            return;
        };
        let n = entries.len();
        if n == 0 {
            return;
        }
        let start = highlighted.unwrap_or(if forward { n - 1 } else { 0 });
        *highlighted = (1..=n)
            .map(|k| if forward { (start + k) % n } else { (start + n - k) % n })
            .find(|&i| entries[i].enabled);
    }

    /// Whether the palette offers `command` enabled.
    fn offers(&self, command: PaletteCommand) -> bool {
        matches!(&self.content, PaletteContent::Commands { entries, .. }
            if entries.iter().any(|e| e.enabled && e.command == command))
    }

    /// The command a press-drag on the handle runs (EDT-009): the
    /// highlighted one, the command used last, if it takes a drag,
    /// otherwise the first enabled entry that does; `None` without one.
    pub fn drag_command(&self) -> Option<PaletteCommand> {
        let PaletteContent::Commands { entries, .. } = &self.content else {
            return None;
        };
        self.highlighted().filter(|c| c.drags()).or_else(|| {
            entries
                .iter()
                .find(|e| e.enabled && e.command.drags())
                .map(|e| e.command)
        })
    }
}

/// The edit state of the plan views: the open edit palette, if any. The
/// reshape tool a palette command starts is the workspace's active point
/// consumer ([`Consumer::Reshape`](crate::workspace::Consumer::Reshape)).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReshapeState {
    pub palette: Option<Palette>,
}

/// Closes the palette when its element is no longer selected or the model
/// changed since it opened, by an edit, an undo or a redo: a change may
/// remove the part, renumber its ring or move it away from where the
/// palette stands, so that a command would act on another part than the
/// one shown.
pub fn close_if_stale(ws: &mut Workspace) {
    let stale = ws.reshape.palette.as_ref().is_some_and(|palette| {
        palette.revision != ws.doc.project.revision || !ws.selection.contains_element(palette.handle.element)
    });
    if stale {
        ws.reshape.palette = None;
    }
}

/// The palette's keys in the plan of `storey`, taken before the view's
/// own (EDT-008): Esc closes the palette, so it does not clear the
/// selection; the up and down arrows move the highlight; Enter returns the
/// highlighted command to run.
pub fn keys(ui: &Ui, ws: &mut Workspace, storey: StoreyId) -> Option<PaletteCommand> {
    let palette = ws.reshape.palette.as_mut().filter(|p| p.storey == storey)?;
    let (escape, down, up, enter) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::Escape),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter),
        )
    });
    if escape {
        ws.reshape.palette = None;
        return None;
    }
    if down {
        palette.step(true);
    }
    if up {
        palette.step(false);
    }
    if enter {
        let command = palette.highlighted();
        if command.is_none() {
            ws.reshape.palette = None;
        }
        return command;
    }
    None
}

/// Shows the palette of the plan of `storey` beside its handle, at the
/// screen point `anchor`: an area over the view with one button per entry,
/// the transforms after a separator, disabled entries with their hint as
/// tooltip; or the lock reason. Returns the command clicked.
pub fn show(ui: &Ui, palette: &Palette, anchor: Pos2) -> Option<PaletteCommand> {
    let mut clicked = None;
    egui::Area::new(egui::Id::new("reshape-palette"))
        .order(egui::Order::Foreground)
        .fixed_pos(anchor + OFFSET)
        .show(ui.ctx(), |ui| {
            // One named group for screen readers (NFR-A11Y-002).
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                node.set_role(egui::accesskit::Role::Group);
                node.set_label(tr!("tool-palette"));
            });
            egui::Frame::popup(ui.style()).show(ui, |ui| match &palette.content {
                PaletteContent::Locked { reason } => {
                    ui.label(reason);
                }
                PaletteContent::Commands { entries, highlighted } => {
                    for (i, entry) in entries.iter().enumerate() {
                        if entry.command == PaletteCommand::TRANSFORMS[0] && i > 0 {
                            ui.separator();
                        }
                        let button = egui::Button::new(entry.command.label())
                            .selected(*highlighted == Some(i))
                            .min_size(vec2(ENTRY_WIDTH, 0.0));
                        let mut response = ui.add_enabled(entry.enabled, button);
                        if let Some(hint) = &entry.hint {
                            response = response.on_disabled_hover_text(hint);
                        }
                        if response.clicked() {
                            clicked = Some(entry.command);
                        }
                    }
                }
            });
        });
    clicked
}

/// Runs `command` of the open palette and closes it (EDT-008): Delete node
/// and Straighten edge as one [`Command::Reshape`] on the palette's part,
/// Move node and Move endpoint start the [`ReshapeTool`] on it (EDT-009),
/// Curve edge and Fillet corner report that curved geometry arrives later.
/// The command becomes the last used on its kind and part class, kept in
/// the preferences. A command the palette does not offer enabled does
/// nothing, and so does any command once the model changed since the
/// palette opened, as [`close_if_stale`] explains.
pub fn run(ws: &mut Workspace, command: PaletteCommand) {
    if let Some(palette) = ws.reshape.palette.take() {
        run_on(ws, palette, command);
    }
}

/// A press-drag on `handle` in the plan of `storey` (EDT-009): runs the
/// part's [drag command](Palette::drag_command), which starts the
/// [`ReshapeTool`] at the handle, so that the drag moves the part. A locked
/// element's handle opens its palette, which says why it cannot be edited
/// (ELM-013); a part without a drag command does nothing. Returns whether
/// a tool started.
pub fn drag(ws: &mut Workspace, storey: StoreyId, handle: Handle) -> bool {
    let Some(palette) = Palette::open(ws, storey, handle) else {
        return false;
    };
    if let PaletteContent::Locked { .. } = palette.content {
        ws.reshape.palette = Some(palette);
        return false;
    }
    let Some(command) = palette.drag_command() else {
        return false;
    };
    run_on(ws, palette, command);
    matches!(ws.active_consumer, Consumer::Reshape(_))
}

/// Runs `command` on the part of `palette`, as [`run`] describes.
fn run_on(ws: &mut Workspace, palette: Palette, command: PaletteCommand) {
    if !palette.offers(command) || palette.revision != ws.doc.project.revision {
        return;
    }
    let key = last_used_key(palette.kind, palette.handle.class);
    if ws.prefs.palette_last.get(&key).map(String::as_str) != Some(command.code()) {
        ws.prefs.palette_last.insert(key, command.code().to_owned());
        ws.requests.push(Request::SavePreferences);
    }
    let reshape = |op| Command::Reshape {
        targets: vec![palette.handle.target()],
        op,
    };
    match command {
        PaletteCommand::DeleteNode => {
            ws.execute(reshape(ReshapeOp::DeleteNode));
            ws.prune_selection();
        }
        PaletteCommand::StraightenEdge => {
            ws.execute(reshape(ReshapeOp::Straighten));
            ws.prune_selection();
        }
        PaletteCommand::MoveNode | PaletteCommand::MoveEndpoint => {
            let selected = ws.selection.elements();
            if let Some(tool) = ReshapeTool::move_node(&ws.doc.project, palette.storey, &palette.handle, &selected) {
                ws.start_reshape(tool);
            }
        }
        PaletteCommand::CurveEdge | PaletteCommand::FilletCorner => ws.info(tr!("tool-palette-curved-geometry")),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use archicraft_model::glam::DVec2;
    use archicraft_model::{ElementId, PartRef};

    use super::*;
    use crate::views::handles::HandleStyle;

    fn palette(entries: &[(PaletteCommand, bool)]) -> Palette {
        Palette {
            storey: StoreyId::new(),
            handle: Handle {
                element: ElementId::new(),
                part: PartRef::Node { ring: 0, index: 0 },
                class: PartClass::Node,
                at: DVec2::ZERO,
                dir: None,
                style: HandleStyle::Active,
            },
            kind: KindTag::Slab,
            revision: 0,
            content: PaletteContent::Commands {
                entries: entries
                    .iter()
                    .map(|&(command, enabled)| Entry {
                        command,
                        enabled,
                        hint: None,
                    })
                    .collect(),
                highlighted: None,
            },
        }
    }

    /// EDT-008: every command reads back from its stored code, and the
    /// codes differ; an unknown code reads as none.
    #[test]
    fn commands_read_back_from_their_codes() {
        for command in PaletteCommand::ALL {
            assert_eq!(PaletteCommand::from_code(command.code()), Some(command));
        }
        let mut codes: Vec<&str> = PaletteCommand::ALL.iter().map(|c| c.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), PaletteCommand::ALL.len());
        assert_eq!(PaletteCommand::from_code("unknown"), None);
    }

    /// EDT-008, NFR-USE-002: the last-used key names the kind by its file
    /// code and the class, so classes of one kind are kept apart.
    #[test]
    fn the_last_used_key_names_kind_and_class() {
        assert_eq!(last_used_key(KindTag::Slab, PartClass::Node), "slab.node");
        assert_eq!(last_used_key(KindTag::Wall, PartClass::WallEnd), "wall.wall-end");
        assert_ne!(
            last_used_key(KindTag::Slab, PartClass::Edge),
            last_used_key(KindTag::Slab, PartClass::Node)
        );
    }

    /// EDT-008: the arrows step over disabled entries and wrap around;
    /// without any enabled entry nothing is highlighted.
    #[test]
    fn the_highlight_steps_over_disabled_entries_and_wraps() {
        use PaletteCommand as C;
        let mut p = palette(&[
            (C::MoveNode, false),
            (C::DeleteNode, true),
            (C::ChamferCorner, false),
            (C::FilletCorner, true),
            (C::Move, false),
        ]);
        p.step(true);
        assert_eq!(p.highlighted(), Some(C::DeleteNode));
        p.step(true);
        assert_eq!(p.highlighted(), Some(C::FilletCorner));
        p.step(true);
        assert_eq!(p.highlighted(), Some(C::DeleteNode));
        p.step(false);
        assert_eq!(p.highlighted(), Some(C::FilletCorner));

        let mut none = palette(&[(C::MoveNode, false), (C::Move, false)]);
        none.step(true);
        assert_eq!(none.highlighted(), None);
    }

    /// EDT-008: a command of a palette opened before the model changed runs
    /// nothing, even before the plan view closes it: the change may have
    /// renumbered the ring, so that its part names another node now. On the
    /// model it opened on, the same command runs.
    #[test]
    fn a_palette_older_than_the_model_runs_nothing() {
        use archicraft_model::samples::FixtureBuilder;

        use crate::document::Document;
        use crate::persistence::prefs::Preferences;

        let mut b = FixtureBuilder::new("palette-run").titled("Palette run");
        let ground = b.storey(0);
        let slab = b.slab(
            ground,
            [(6.0, 0.0), (12.0, 0.0), (12.0, 9.0), (9.0, 11.0), (6.0, 9.0)]
                .map(|(x, y)| DVec2::new(x, y))
                .to_vec(),
            Vec::new(),
        );
        b.commit();
        let mut ws = Workspace::new(Document::new(b.finish(), 100), Preferences::default());
        let handle = |index| Handle {
            element: slab,
            part: PartRef::Node { ring: 0, index },
            class: PartClass::Node,
            at: DVec2::ZERO,
            dir: None,
            style: HandleStyle::Active,
        };
        let nodes = |ws: &Workspace| {
            let element = ws.doc.project.element(slab).unwrap();
            element
                .kind
                .part_refs()
                .iter()
                .filter(|part| element.kind.part_class(part) == Some(PartClass::Node))
                .count()
        };

        ws.reshape.palette = Palette::open(&ws, ground, handle(3));
        assert!(ws.execute(Command::Reshape {
            targets: vec![handle(0).target()],
            op: ReshapeOp::DeleteNode,
        }));
        assert_eq!(nodes(&ws), 4);
        run(&mut ws, PaletteCommand::DeleteNode);
        assert_eq!(nodes(&ws), 4, "the palette was older than the model");
        assert!(ws.reshape.palette.is_none());

        ws.reshape.palette = Palette::open(&ws, ground, handle(3));
        run(&mut ws, PaletteCommand::DeleteNode);
        assert_eq!(nodes(&ws), 3);
    }
}
