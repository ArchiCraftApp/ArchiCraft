//! Moving the selection region (SEL-005): a point-input consumer that takes
//! a base point, then the point it moves to, clicked or typed as a distance
//! from it. It creates no command: the region is workspace state, so the
//! workspace takes the vector and the model stays as it is.

use archicraft_model::glam::DVec2;
use archicraft_model::{Project, StoreyId};

use crate::input::{Expect, InputConsumer, KeyHint, Outcome, Preview, Resolved, StepSpec};
use crate::tr;

/// The consumer moving the selection region (SEL-005): the base point, then
/// the target point; the region's outline follows the pointer meanwhile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveRegionTool {
    /// The region's corners where it is, for the preview.
    outline: Vec<DVec2>,
    base: Option<DVec2>,
    /// The storey the base point was clicked on.
    pub storey: Option<StoreyId>,
    moved: Option<DVec2>,
}

impl MoveRegionTool {
    /// Moves the region whose corners are `outline`.
    pub fn new(outline: Vec<DVec2>) -> Self {
        Self {
            outline,
            ..Self::default()
        }
    }

    /// The vector the region moves by, once both points are taken.
    pub fn moved(&self) -> Option<DVec2> {
        self.moved
    }
}

impl InputConsumer for MoveRegionTool {
    fn step(&self) -> Option<StepSpec> {
        if self.moved.is_some() {
            return None;
        }
        let step = match self.base {
            None => StepSpec::new(tr!("prompt-move-region-base"), Expect::Point),
            Some(from) => StepSpec::new(tr!("prompt-move-region-target"), Expect::Distance { from }),
        };
        let mut hints = Vec::new();
        if self.base.is_some() {
            hints.push(KeyHint::new("Tab", tr!("prompt-move-region-key-next-field")));
            hints.push(KeyHint::new("Shift", tr!("prompt-move-region-key-constrain")));
        }
        hints.push(KeyHint::new("Esc", tr!("prompt-move-region-key-cancel")));
        Some(StepSpec { hints, ..step })
    }

    /// The base point: the typed distance of the second step starts there.
    fn reference_point(&self) -> Option<DVec2> {
        self.base
    }

    /// The region's outline moved from the base point to the pointer.
    fn preview(&self, _project: &Project, resolved: &Resolved) -> Preview {
        let by = self.base.map_or(DVec2::ZERO, |base| resolved.point - base);
        Preview {
            outlines: vec![(self.outline.iter().map(|p| *p + by).collect(), true)],
            ..Preview::default()
        }
    }

    fn commit(&mut self, _project: &Project, storey: StoreyId, point: DVec2) -> Outcome {
        match self.base {
            None => {
                self.base = Some(point);
                self.storey = Some(storey);
                Outcome::Continue
            }
            Some(base) => {
                self.moved = Some(point - base);
                Outcome::Done
            }
        }
    }

    fn cancel_step(&mut self) -> bool {
        self.storey = None;
        self.moved.is_none() && self.base.take().is_some()
    }

    fn backspace(&mut self) -> bool {
        self.cancel_step()
    }

    fn finish(&mut self, _project: &Project) -> Outcome {
        Outcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use archicraft_model::template::default_metric_project;

    use super::*;

    /// SEL-005: the consumer takes a base point and a target point and
    /// yields the vector between them; Esc returns to the base point.
    #[test]
    fn moving_the_region_takes_a_base_and_a_target_point() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let mut tool = MoveRegionTool::new(vec![DVec2::ZERO, DVec2::X, DVec2::ONE]);
        assert_eq!(tool.step().map(|s| s.expects), Some(Expect::Point));
        assert_eq!(tool.commit(&project, storey, DVec2::new(1.0, 1.0)), Outcome::Continue);
        assert!(tool.cancel_step(), "Esc takes the base point back");
        assert!(!tool.cancel_step());
        tool.commit(&project, storey, DVec2::new(1.0, 1.0));
        assert_eq!(
            tool.step().map(|s| s.expects),
            Some(Expect::Distance {
                from: DVec2::new(1.0, 1.0)
            })
        );
        assert_eq!(tool.commit(&project, storey, DVec2::new(4.0, 0.0)), Outcome::Done);
        assert_eq!(tool.moved(), Some(DVec2::new(3.0, -1.0)));
        assert_eq!(tool.step(), None);
    }
}
