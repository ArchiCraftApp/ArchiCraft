//! Transformations of elements (EDT-001, EDT-006, EDT-007).
//!
//! A [`Transform`] is plain data, so commands that carry one stay
//! replayable from the journal: a move by a 3D vector (a vertical move is a
//! move along Z), a rotation in plan, a mirror about a plan axis, a scale in
//! plan about a reference point, and a rotation about any 3D axis. Every
//! element kind applies it to its own parameters through
//! [`crate::kinds::Kind::transform`], so a mirror mirrors parameters, not
//! meshes, and refuses with [`TransformError::Unsupported`], naming its kind,
//! what its parameters cannot represent (EDT-007). What a kind accepts is
//! declared in its descriptor as a [`TransformSupport`], one flag per
//! [`TransformClass`], so the user interface can tell beforehand.

use std::f64::consts::FRAC_PI_2;
use std::fmt;

use glam::{DAffine2, DAffine3, DMat2, DMat3, DVec2, DVec3};
use serde::{Deserialize, Serialize};

use crate::ids::StoreyId;
use crate::kinds::KindDescriptor;
use crate::message::Message;
use crate::storey::StoreyList;
use crate::tolerance::{ANGLE_TOLERANCE, near_zero};

/// A transformation of elements (EDT-001, EDT-006, EDT-007). Angles are
/// counter-clockwise in radians, seen from above for plan rotations and
/// right-handed about the axis for [`Transform::RotateAxis`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Transform {
    /// A move by `delta`; with a zero `z` a plan move, otherwise a vertical
    /// move, with or without a plan part (EDT-001).
    Move { delta: DVec3 },
    /// A rotation in plan about `center` (EDT-001).
    Rotate { center: DVec2, angle: f64 },
    /// A mirror about the vertical plane through the plan points `a` and
    /// `b` (EDT-001).
    Mirror { a: DVec2, b: DVec2 },
    /// A scale in plan about `reference` by `factor` along x and y
    /// (EDT-006). Heights are not scaled.
    Scale { reference: DVec2, factor: DVec2 },
    /// A rotation about the axis through `point` along `axis` (EDT-007).
    /// About a vertical axis it is a plan rotation.
    RotateAxis { point: DVec3, axis: DVec3, angle: f64 },
}

/// What a [`Transform`] does to an element, as far as a kind's parameters
/// are concerned (EDT-007): the classes a kind accepts are its
/// [`TransformSupport`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TransformClass {
    /// A plan move ([`Transform::Move`] without a vertical part). Every
    /// kind accepts it.
    PlanTranslation,
    /// A rotation in plan ([`Transform::Rotate`], or
    /// [`Transform::RotateAxis`] about a vertical axis).
    PlanIsometry,
    /// A mirror ([`Transform::Mirror`]): reverses orientation.
    PlanReflection,
    /// A move with a vertical part ([`Transform::Move`] with a non-zero
    /// `z`).
    Vertical,
    /// A [`Transform::Scale`] by the same factor along x and y.
    UniformPlanScale,
    /// A [`Transform::Scale`] by different factors along x and y.
    NonUniformPlanScale,
    /// A [`Transform::RotateAxis`] about an axis that is not vertical.
    TiltedRotation,
}

impl TransformClass {
    /// Every class, in declaration order.
    pub const ALL: [TransformClass; 7] = [
        TransformClass::PlanTranslation,
        TransformClass::PlanIsometry,
        TransformClass::PlanReflection,
        TransformClass::Vertical,
        TransformClass::UniformPlanScale,
        TransformClass::NonUniformPlanScale,
        TransformClass::TiltedRotation,
    ];

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Message key of the refusal of this class (EDT-007), with a `kinds`
    /// argument: the kind's noun in the plural.
    fn refusal_key(self) -> &'static str {
        match self {
            TransformClass::PlanTranslation => "model-transform-refused-move",
            TransformClass::PlanIsometry => "model-transform-refused-rotation",
            TransformClass::PlanReflection => "model-transform-refused-mirror",
            TransformClass::Vertical => "model-transform-refused-vertical",
            TransformClass::UniformPlanScale => "model-transform-refused-scale",
            TransformClass::NonUniformPlanScale => "model-transform-refused-uneven-scale",
            TransformClass::TiltedRotation => "model-transform-refused-tilted",
        }
    }
}

/// The [`TransformClass`]es a kind's transform hook accepts (EDT-007),
/// declared in [`KindDescriptor::transforms`] so that the user interface can
/// tell before it asks. The hook refuses every other class. An element may
/// still refuse an accepted class for a reason of its own, such as a column
/// whose profile has no mirror image (PRF-004).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransformSupport(u8);

impl TransformSupport {
    /// Plan moves only, which every kind accepts.
    pub const TRANSLATION: Self = Self(TransformClass::PlanTranslation.bit());
    /// Plan moves, rotations and mirrors: the rigid motions in plan.
    pub const PLAN_RIGID: Self = Self::TRANSLATION
        .with(TransformClass::PlanIsometry)
        .with(TransformClass::PlanReflection);

    /// Every transformation that keeps vertical lines vertical: all but
    /// [`TransformClass::TiltedRotation`]. Walls and slabs accept it
    /// (EDT-001, EDT-006).
    pub const UPRIGHT: Self = Self::PLAN_RIGID
        .with(TransformClass::Vertical)
        .with(TransformClass::UniformPlanScale)
        .with(TransformClass::NonUniformPlanScale);

    /// This support plus `class`.
    pub const fn with(self, class: TransformClass) -> Self {
        Self(self.0 | class.bit())
    }

    /// This support without `class`.
    pub const fn without(self, class: TransformClass) -> Self {
        Self(self.0 & !class.bit())
    }

    /// Whether `class` is accepted.
    pub const fn accepts(self, class: TransformClass) -> bool {
        self.0 & class.bit() != 0
    }
}

/// A transformation cannot be applied (EDT-007). Commands turn it into a
/// message naming the element ([`TransformError::message`]).
#[derive(Clone, Debug, PartialEq)]
pub enum TransformError {
    /// The transformation's parameters are invalid, for example a scale
    /// factor of zero, found before any kind is asked; or the transformed
    /// element would be, for example a vertical move that puts a wall's
    /// storey-linked top below its base.
    Invalid(Message),
    /// The element's kind cannot represent the result. `kind_noun` is the
    /// kind's [`KindDescriptor::noun_key`]; `reason` the message the user
    /// is told, naming the kind.
    Unsupported { kind_noun: &'static str, reason: Message },
}

impl TransformError {
    /// The standard refusal of `class` by the kind `descriptor` describes,
    /// for example "Only rotations about a vertical axis apply to walls."
    pub fn unsupported(descriptor: &KindDescriptor, class: TransformClass) -> Self {
        Self::refused(descriptor, class.refusal_key())
    }

    /// A refusal by the kind `descriptor` describes with the message key
    /// `key`, which takes the kind's plural noun as `kinds`.
    pub fn refused(descriptor: &KindDescriptor, key: &'static str) -> Self {
        let kinds = Message::new(descriptor.noun_key).count("count", 2);
        TransformError::Unsupported {
            kind_noun: descriptor.noun_key,
            reason: Message::new(key).nested("kinds", kinds),
        }
    }

    /// What the user is told (NFR-L10N-001).
    pub fn message(&self) -> &Message {
        match self {
            TransformError::Invalid(message) => message,
            TransformError::Unsupported { reason, .. } => reason,
        }
    }
}

/// The key form of the message, for example
/// `model-transform-refused-tilted(kinds=model-kind-wall-noun(count=2))`.
impl fmt::Display for TransformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message().fmt(f)
    }
}

impl std::error::Error for TransformError {}

/// What a kind needs to know beyond its parameters to transform an element:
/// its home storey and the project's storeys, against which a vertical move
/// is checked (ELM-006).
#[derive(Clone, Copy, Debug)]
pub struct TransformContext<'a> {
    storeys: Option<(StoreyId, &'a StoreyList)>,
}

impl<'a> TransformContext<'a> {
    /// The context of an element on `home` in a project with `storeys`.
    pub fn new(home: StoreyId, storeys: &'a StoreyList) -> Self {
        Self {
            storeys: Some((home, storeys)),
        }
    }

    /// The context of an element outside a project, for plan
    /// transformations, which do not depend on storeys.
    pub fn plan() -> Self {
        Self { storeys: None }
    }

    /// The home storey and the project's storeys, `None` outside a project.
    pub fn storeys(&self) -> Option<(StoreyId, &'a StoreyList)> {
        self.storeys
    }
}

/// Something a transformation could not apply in full, which the user is
/// told (EDT-006).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransformNote {
    /// A scale left this parameter as it was, such as a wall's thickness:
    /// the element was scaled in position only. `parameter` is the key of
    /// the parameter's [`crate::fields::FieldSpec`].
    NotScaled { parameter: &'static str },
}

/// A transformed element payload and what the transformation could not
/// apply (EDT-006).
#[derive(Clone, Debug, PartialEq)]
pub struct Transformed<T> {
    pub value: T,
    pub notes: Vec<TransformNote>,
}

impl<T> Transformed<T> {
    /// A result applied in full.
    pub fn new(value: T) -> Self {
        Self {
            value,
            notes: Vec::new(),
        }
    }

    /// The same notes with the value mapped, for example into its
    /// [`crate::kinds::ElementKind`] variant.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Transformed<U> {
        Transformed {
            value: f(self.value),
            notes: self.notes,
        }
    }
}

/// `(sin, cos)` of `angle`, exact for whole quarter turns (up to the
/// rounding of `angle`, [`near_zero`]), so that turning
/// by ±90° does not drift (archicraft-t362) and stored coordinates stay
/// stable.
pub(crate) fn sin_cos(angle: f64) -> (f64, f64) {
    let quarters = (angle / FRAC_PI_2).round();
    if near_zero(angle - quarters * FRAC_PI_2, angle) {
        match quarters.rem_euclid(4.0) as u8 {
            0 => return (0.0, 1.0),
            1 => return (1.0, 0.0),
            2 => return (0.0, -1.0),
            _ => return (-1.0, 0.0),
        }
    }
    angle.sin_cos()
}

/// The plan rotation by `angle` about `center`.
fn plan_rotation(center: DVec2, angle: f64) -> DAffine2 {
    let (sin, cos) = sin_cos(angle);
    let linear = DMat2::from_cols(DVec2::new(cos, sin), DVec2::new(-sin, cos));
    DAffine2::from_mat2_translation(linear, center - linear * center)
}

/// A plan transformation as a 3D one that keeps heights.
fn lift(plan: DAffine2) -> DAffine3 {
    let m = plan.matrix2;
    DAffine3::from_mat3_translation(
        DMat3::from_cols(m.x_axis.extend(0.0), m.y_axis.extend(0.0), DVec3::Z),
        plan.translation.extend(0.0),
    )
}

impl Transform {
    /// A vertical move by `dz` (EDT-001).
    pub fn vertical(dz: f64) -> Self {
        Transform::Move {
            delta: DVec3::new(0.0, 0.0, dz),
        }
    }

    /// A plan move by `delta` (EDT-001).
    pub fn plan_move(delta: DVec2) -> Self {
        Transform::Move {
            delta: delta.extend(0.0),
        }
    }

    /// Checks the parameters: every value finite, scale factors greater
    /// than zero (a negative one would be a hidden mirror, which is
    /// [`Transform::Mirror`]'s job), mirror points apart and rotation axes
    /// of non-zero length. Called before any kind sees the transformation.
    pub fn validate(&self) -> Result<(), TransformError> {
        let invalid = |key| Err(TransformError::Invalid(Message::new(key)));
        let finite = match *self {
            Transform::Move { delta } => delta.is_finite(),
            Transform::Rotate { center, angle } => center.is_finite() && angle.is_finite(),
            Transform::Mirror { a, b } => a.is_finite() && b.is_finite(),
            Transform::Scale { reference, factor } => reference.is_finite() && factor.is_finite(),
            Transform::RotateAxis { point, axis, angle } => point.is_finite() && axis.is_finite() && angle.is_finite(),
        };
        if !finite {
            return invalid("model-transform-not-finite");
        }
        match *self {
            Transform::Scale { factor, .. } if factor.min_element() <= 0.0 => {
                invalid("model-transform-scale-not-positive")
            }
            Transform::Mirror { a, b } if (b - a).try_normalize().is_none() => {
                invalid("model-transform-mirror-points-coincide")
            }
            Transform::RotateAxis { axis, .. } if axis.try_normalize().is_none() => {
                invalid("model-transform-axis-zero")
            }
            _ => Ok(()),
        }
    }

    /// What the transformation does, as far as kinds are concerned.
    /// Meaningful for valid transformations ([`Transform::validate`]).
    pub fn class(&self) -> TransformClass {
        match *self {
            Transform::Move { delta } if delta.z == 0.0 => TransformClass::PlanTranslation,
            Transform::Move { .. } => TransformClass::Vertical,
            Transform::Rotate { .. } => TransformClass::PlanIsometry,
            Transform::Mirror { .. } => TransformClass::PlanReflection,
            Transform::Scale { factor, .. } if factor.x == factor.y => TransformClass::UniformPlanScale,
            Transform::Scale { .. } => TransformClass::NonUniformPlanScale,
            Transform::RotateAxis { axis, .. } if self.vertical_axis(axis).is_some() => TransformClass::PlanIsometry,
            Transform::RotateAxis { .. } => TransformClass::TiltedRotation,
        }
    }

    /// `+1.0` or `-1.0` if `axis` points up or down within
    /// [`ANGLE_TOLERANCE`], `None` if it is tilted (or zero).
    fn vertical_axis(&self, axis: DVec3) -> Option<f64> {
        let length = axis.length();
        // The sine of the angle between the axis and the vertical.
        let vertical = length > 0.0 && axis.truncate().length() <= ANGLE_TOLERANCE * length;
        vertical.then(|| axis.z.signum())
    }

    /// The plan part of the transformation: everything but the vertical
    /// part of a move, `None` for a rotation about a tilted axis, which has
    /// none, and for a mirror about two coinciding points, which is invalid.
    /// Rotations by whole quarter turns are exact.
    pub fn plan(&self) -> Option<DAffine2> {
        match *self {
            Transform::Move { delta } => Some(DAffine2::from_translation(delta.truncate())),
            Transform::Rotate { center, angle } => Some(plan_rotation(center, angle)),
            Transform::Mirror { a, b } => {
                let d = (b - a).try_normalize()?;
                // Reflection matrix 2·d·dᵀ − I.
                let linear = DMat2::from_cols(
                    DVec2::new(2.0 * d.x * d.x - 1.0, 2.0 * d.x * d.y),
                    DVec2::new(2.0 * d.x * d.y, 2.0 * d.y * d.y - 1.0),
                );
                Some(DAffine2::from_mat2_translation(linear, a - linear * a))
            }
            Transform::Scale { reference, factor } => {
                let linear = DMat2::from_diagonal(factor);
                Some(DAffine2::from_mat2_translation(linear, reference - linear * reference))
            }
            Transform::RotateAxis { point, axis, angle } => {
                let sign = self.vertical_axis(axis)?;
                Some(plan_rotation(point.truncate(), sign * angle))
            }
        }
    }

    /// The vertical part of a move, zero for every other transformation
    /// except a rotation about a tilted axis, which has no separate one.
    pub fn dz(&self) -> f64 {
        match *self {
            Transform::Move { delta } => delta.z,
            _ => 0.0,
        }
    }

    /// The transformation as a 3D affine map. Meaningful for valid
    /// transformations ([`Transform::validate`]); an invalid one, such as a
    /// mirror about two coinciding points, gives the identity rather than a
    /// panic.
    pub fn affine(&self) -> DAffine3 {
        if let Some(plan) = self.plan() {
            return DAffine3::from_translation(DVec3::Z * self.dz()) * lift(plan);
        }
        match *self {
            Transform::RotateAxis { point, axis, angle } => match axis.try_normalize() {
                Some(axis) => {
                    DAffine3::from_translation(point)
                        * DAffine3::from_axis_angle(axis, angle)
                        * DAffine3::from_translation(-point)
                }
                None => DAffine3::IDENTITY,
            },
            _ => DAffine3::IDENTITY,
        }
    }

    /// The transformed point. A move is a plain addition, so moves do not
    /// drift (EDT-001).
    pub fn apply_point(&self, p: DVec3) -> DVec3 {
        if let Transform::Move { delta } = *self {
            return p + delta;
        }
        self.affine().transform_point3(p)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        a.distance(b) < 1e-12
    }

    /// EDT-001, EDT-006, EDT-007: the affine map of every variant moves
    /// sample points where the transformation puts them.
    #[test]
    fn affine_maps_sample_points_for_every_variant() {
        let p = DVec3::new(3.0, 1.0, 2.0);
        let cases = [
            (
                Transform::Move {
                    delta: DVec3::new(1.0, -2.0, 0.5),
                },
                DVec3::new(4.0, -1.0, 2.5),
            ),
            (Transform::vertical(-0.25), DVec3::new(3.0, 1.0, 1.75)),
            (
                Transform::Rotate {
                    center: DVec2::new(1.0, 1.0),
                    angle: FRAC_PI_2,
                },
                DVec3::new(1.0, 3.0, 2.0),
            ),
            (
                Transform::Mirror {
                    a: DVec2::new(1.0, 0.0),
                    b: DVec2::new(1.0, 5.0),
                },
                DVec3::new(-1.0, 1.0, 2.0),
            ),
            (
                Transform::Scale {
                    reference: DVec2::new(1.0, 1.0),
                    factor: DVec2::new(2.0, 3.0),
                },
                DVec3::new(5.0, 1.0, 2.0),
            ),
            (
                Transform::RotateAxis {
                    point: DVec3::new(1.0, 1.0, 7.0),
                    axis: DVec3::new(0.0, 0.0, -3.0),
                    angle: FRAC_PI_2,
                },
                DVec3::new(1.0, -1.0, 2.0),
            ),
            (
                // About the X axis through (0, 0, 1): (y, z - 1) turns a
                // quarter counter-clockwise.
                Transform::RotateAxis {
                    point: DVec3::new(0.0, 0.0, 1.0),
                    axis: DVec3::X,
                    angle: FRAC_PI_2,
                },
                DVec3::new(3.0, -1.0, 2.0),
            ),
        ];
        for (t, expected) in cases {
            assert!(t.validate().is_ok(), "{t:?}");
            let mapped = t.affine().transform_point3(p);
            assert!(close(mapped, expected), "{t:?}: {mapped}");
            assert!(close(t.apply_point(p), expected), "{t:?}");
        }
    }

    /// Rotations by whole quarter turns are exact, so turning back and forth
    /// does not drift (archicraft-t362).
    #[test]
    fn quarter_turns_are_exact() {
        let p = DVec2::new(3.0, 1.0);
        for quarters in -4..=4 {
            let t = Transform::Rotate {
                center: DVec2::new(1.0, 1.0),
                angle: f64::from(quarters) * FRAC_PI_2,
            };
            let back = Transform::Rotate {
                center: DVec2::new(1.0, 1.0),
                angle: -f64::from(quarters) * FRAC_PI_2,
            };
            let there = t.plan().unwrap().transform_point2(p);
            assert_eq!(there.fract(), DVec2::ZERO, "{quarters}: {there}");
            assert_eq!(back.plan().unwrap().transform_point2(there), p);
        }
        let half = Transform::Rotate {
            center: DVec2::ZERO,
            angle: PI,
        };
        assert_eq!(half.plan().unwrap().transform_point2(p), -p);
    }

    /// A move adds exactly, without a matrix product (EDT-001).
    #[test]
    fn moves_add_exactly() {
        let t = Transform::plan_move(DVec2::new(0.1, 0.2));
        assert_eq!(
            t.apply_point(DVec3::new(0.7, 0.0, 0.0)),
            DVec3::new(0.7 + 0.1, 0.2, 0.0)
        );
        assert_eq!(
            t.plan().unwrap().transform_point2(DVec2::new(0.7, 0.0)),
            DVec2::new(0.7 + 0.1, 0.2)
        );
    }

    /// EDT-007: transformations are classified by what they do to a kind's
    /// parameters.
    #[test]
    fn transformations_are_classified() {
        use TransformClass::*;
        let cases = [
            (Transform::plan_move(DVec2::ONE), PlanTranslation),
            (Transform::vertical(0.5), Vertical),
            (
                Transform::Move {
                    delta: DVec3::new(1.0, 0.0, 0.5),
                },
                Vertical,
            ),
            (
                Transform::Rotate {
                    center: DVec2::ZERO,
                    angle: 1.0,
                },
                PlanIsometry,
            ),
            (
                Transform::Mirror {
                    a: DVec2::ZERO,
                    b: DVec2::Y,
                },
                PlanReflection,
            ),
            (
                Transform::Scale {
                    reference: DVec2::ZERO,
                    factor: DVec2::new(2.0, 2.0),
                },
                UniformPlanScale,
            ),
            (
                Transform::Scale {
                    reference: DVec2::ZERO,
                    factor: DVec2::new(2.0, 1.0),
                },
                NonUniformPlanScale,
            ),
            (
                Transform::RotateAxis {
                    point: DVec3::ZERO,
                    axis: DVec3::Z,
                    angle: 1.0,
                },
                PlanIsometry,
            ),
            (
                Transform::RotateAxis {
                    point: DVec3::ZERO,
                    axis: DVec3::NEG_Z * 2.0,
                    angle: 1.0,
                },
                PlanIsometry,
            ),
            (
                Transform::RotateAxis {
                    point: DVec3::ZERO,
                    axis: DVec3::X,
                    angle: 1.0,
                },
                TiltedRotation,
            ),
            (
                Transform::RotateAxis {
                    point: DVec3::ZERO,
                    axis: DVec3::new(0.0, 0.01, 1.0),
                    angle: 1.0,
                },
                TiltedRotation,
            ),
        ];
        for (t, class) in cases {
            assert_eq!(t.class(), class, "{t:?}");
            assert_eq!(t.plan().is_none(), class == TiltedRotation, "{t:?}");
        }
    }

    /// EDT-006, EDT-007: invalid parameters are rejected with a message
    /// that says what is wrong, before any kind is asked.
    #[test]
    fn invalid_parameters_are_rejected_with_a_message() {
        let key = |t: Transform| match t.validate() {
            Err(TransformError::Invalid(message)) => message.key(),
            other => panic!("{t:?}: {other:?}"),
        };
        let scale = |x, y| Transform::Scale {
            reference: DVec2::ZERO,
            factor: DVec2::new(x, y),
        };
        assert_eq!(key(scale(0.0, 1.0)), "model-transform-scale-not-positive");
        assert_eq!(key(scale(2.0, -1.0)), "model-transform-scale-not-positive");
        assert_eq!(key(scale(f64::INFINITY, 1.0)), "model-transform-not-finite");
        assert_eq!(key(Transform::vertical(f64::NAN)), "model-transform-not-finite");
        assert_eq!(
            key(Transform::Rotate {
                center: DVec2::ZERO,
                angle: f64::NAN
            }),
            "model-transform-not-finite"
        );
        assert_eq!(
            key(Transform::Mirror {
                a: DVec2::ONE,
                b: DVec2::ONE
            }),
            "model-transform-mirror-points-coincide"
        );
        assert_eq!(
            key(Transform::RotateAxis {
                point: DVec3::ZERO,
                axis: DVec3::ZERO,
                angle: 1.0
            }),
            "model-transform-axis-zero"
        );
    }

    /// Invalid transformations, which may come from user input or a
    /// journal, map points by the identity instead of panicking.
    #[test]
    fn invalid_transformations_map_without_panicking() {
        let p = DVec3::new(3.0, 1.0, 2.0);
        let invalid = [
            Transform::Mirror {
                a: DVec2::ONE,
                b: DVec2::ONE,
            },
            Transform::Mirror {
                a: DVec2::ZERO,
                b: DVec2::new(f64::NAN, 1.0),
            },
            Transform::RotateAxis {
                point: DVec3::ZERO,
                axis: DVec3::ZERO,
                angle: 1.0,
            },
        ];
        for t in invalid {
            assert!(t.validate().is_err(), "{t:?}");
            assert_eq!(t.affine(), DAffine3::IDENTITY, "{t:?}");
            assert_eq!(t.apply_point(p), p, "{t:?}");
        }
    }

    /// EDT-007: support is one flag per class.
    #[test]
    fn support_flags_accept_their_classes_only() {
        let rigid = TransformSupport::PLAN_RIGID;
        for class in TransformClass::ALL {
            let expected = matches!(
                class,
                TransformClass::PlanTranslation | TransformClass::PlanIsometry | TransformClass::PlanReflection
            );
            assert_eq!(rigid.accepts(class), expected, "{class:?}");
            assert!(rigid.with(class).accepts(class));
            assert!(!rigid.without(class).accepts(class));
        }
    }
}
