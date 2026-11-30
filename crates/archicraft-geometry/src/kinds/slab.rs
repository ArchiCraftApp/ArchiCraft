//! The slab generator (SLB-001, SLB-002, SLB-003): the outline with its
//! holes extruded between the slab's bottom and top.

use archicraft_model::Slab;
use geo::MultiPolygon;

use super::{EvalContext, GeometryKind, polygon};
use crate::GeometryError;
use crate::evaluate::{BodyPart, ElementGeometry};
use crate::extrude::extrude;

impl GeometryKind for Slab {
    fn evaluate(&self, ctx: &EvalContext<'_>) -> Result<ElementGeometry, GeometryError> {
        let (bottom, top) = self.local_extent(ctx)?;
        let (outer, holes) = self.outline.to_points();
        let mesh = extrude(&outer, &holes, bottom, top)?;
        Ok(ElementGeometry {
            parts: vec![BodyPart {
                name: "Body".to_owned(),
                material: Some(self.material),
                mesh,
            }],
            axis: Vec::new(),
            children: Vec::new(),
        })
    }

    /// The outline minus its holes, which the body is extruded from
    /// (SEL-002).
    fn plan_footprint(&self, _ctx: &EvalContext<'_>, _geometry: &ElementGeometry) -> MultiPolygon<f64> {
        let (outer, holes) = self.outline.to_points();
        MultiPolygon(vec![polygon(&outer, &holes)])
    }
}
