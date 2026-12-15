//! Musical time values and their conversion to the canonical timeline.

use crate::DomainError;
use crate::domain::timeline::{ProjectTimebase, TimelineTick};
use serde::de::Error as DeserializeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// A non-negative normalized fraction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
pub struct MusicalFraction {
    pub numerator: u32,
    pub denominator: u32,
}

impl MusicalFraction {
    /// Creates and reduces a non-negative fraction.
    ///
    /// # Errors
    ///
    /// Returns an error when denominator is zero.
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, DomainError> {
        if denominator == 0 {
            return Err(invalid_value("fraction denominator must be positive"));
        }
        let divisor = gcd(numerator, denominator);
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }
}

impl Default for MusicalFraction {
    fn default() -> Self {
        Self {
            numerator: 0,
            denominator: 1,
        }
    }
}

impl Serialize for MusicalFraction {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct FractionFields {
            numerator: u32,
            denominator: u32,
        }

        let fraction = MusicalFraction::new(self.numerator, self.denominator)
            .map_err(serde::ser::Error::custom)?;
        FractionFields {
            numerator: fraction.numerator,
            denominator: fraction.denominator,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MusicalFraction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FractionFields {
            numerator: u32,
            denominator: u32,
        }

        let fields = FractionFields::deserialize(deserializer)?;
        MusicalFraction::new(fields.numerator, fields.denominator).map_err(D::Error::custom)
    }
}

/// A one-origin bar and beat position with an optional beat-relative offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ts_rs::TS)]
#[ts(type = "string")]
pub struct MusicalPosition {
    pub bar: u32,
    pub beat: u32,
    pub offset: MusicalFraction,
}

impl MusicalPosition {
    /// Creates a position and validates its beat-relative offset.
    ///
    /// # Errors
    ///
    /// Returns an error when the bar or beat is zero, or when the offset is
    /// not a proper fraction.
    pub fn new(bar: u32, beat: u32, offset: MusicalFraction) -> Result<Self, DomainError> {
        if bar == 0 {
            return Err(invalid_value("bar must be one or greater"));
        }
        if beat == 0 {
            return Err(invalid_value("beat must be one or greater"));
        }
        if offset.denominator == 0 {
            return Err(invalid_value(
                "position offset denominator must be positive",
            ));
        }
        if offset.numerator >= offset.denominator {
            return Err(invalid_value("position offset must be less than one beat"));
        }
        let offset = MusicalFraction::new(offset.numerator, offset.denominator)?;
        Ok(Self { bar, beat, offset })
    }
}

impl fmt::Display for MusicalPosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.bar, self.beat)?;
        if self.offset.numerator != 0 {
            write!(
                formatter,
                "+{}/{}",
                self.offset.numerator, self.offset.denominator
            )?;
        }
        Ok(())
    }
}

impl FromStr for MusicalPosition {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        let (bar, beat_with_offset) = value
            .split_once(':')
            .ok_or_else(|| {
                invalid_value(
                    "position must use bar:beat or bar:beat+fraction notation; the optional fraction is relative to one beat",
                )
            })?;
        let (beat, offset) = match beat_with_offset.split_once('+') {
            Some((beat, fraction)) => (beat, parse_fraction(fraction, "position offset")?),
            None => (
                beat_with_offset,
                MusicalFraction::new(0, 1).expect("constant fraction is valid"),
            ),
        };
        let bar = parse_u32(bar, "bar")?;
        let beat = parse_u32(beat, "beat")?;
        MusicalPosition::new(bar, beat, offset)
    }
}

impl Serialize for MusicalPosition {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MusicalPosition {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl schemars::JsonSchema for MusicalPosition {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MusicalPosition".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^\s*\+?[0-9]+\s*:\s*[0-9]+\s*(?:\+\s*\+?[0-9]+\s*/\s*\+?[0-9]+\s*)?$",
            "description": "One-origin bar:beat position with an optional beat-relative fraction."
        })
    }
}

/// A positive duration expressed as a fraction of a whole note.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ts_rs::TS)]
#[ts(type = "string")]
pub struct MusicalDuration {
    pub numerator: u32,
    pub denominator: u32,
}

impl MusicalDuration {
    /// Creates and reduces a positive musical duration.
    ///
    /// # Errors
    ///
    /// Returns an error when the numerator is zero or the denominator is zero.
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, DomainError> {
        if numerator == 0 {
            return Err(invalid_value("duration numerator must be positive"));
        }
        let fraction = MusicalFraction::new(numerator, denominator)?;
        Ok(Self {
            numerator: fraction.numerator,
            denominator: fraction.denominator,
        })
    }
}

impl fmt::Display for MusicalDuration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.numerator, self.denominator)
    }
}

impl FromStr for MusicalDuration {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let fraction = parse_fraction(value.trim(), "duration")?;
        MusicalDuration::new(fraction.numerator, fraction.denominator)
    }
}

impl Serialize for MusicalDuration {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MusicalDuration {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl schemars::JsonSchema for MusicalDuration {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MusicalDuration".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^\s*\+?[0-9]+\s*/\s*\+?[0-9]+\s*$",
            "description": "A positive duration expressed as a fraction of a whole note."
        })
    }
}

/// A non-negative offset expressed as a fraction of a whole note.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ts_rs::TS)]
#[ts(type = "string")]
pub struct MusicalOffset {
    pub numerator: u32,
    pub denominator: u32,
}

impl MusicalOffset {
    /// Creates and reduces a non-negative musical offset.
    ///
    /// # Errors
    ///
    /// Returns an error when the denominator is zero.
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, DomainError> {
        let fraction = MusicalFraction::new(numerator, denominator)?;
        Ok(Self {
            numerator: fraction.numerator,
            denominator: fraction.denominator,
        })
    }
}

impl fmt::Display for MusicalOffset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.numerator, self.denominator)
    }
}

impl FromStr for MusicalOffset {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let fraction = parse_fraction(value.trim(), "offset")?;
        Self::new(fraction.numerator, fraction.denominator)
    }
}

impl Serialize for MusicalOffset {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MusicalOffset {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl schemars::JsonSchema for MusicalOffset {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MusicalOffset".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^\s*\+?[0-9]+\s*/\s*\+?[0-9]+\s*$",
            "description": "A non-negative offset expressed as a fraction of a whole note."
        })
    }
}

/// A signed whole-note fraction used to move musical events in either direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, ts_rs::TS)]
#[ts(type = "string")]
pub struct MusicalTimeDelta {
    /// The reduced signed numerator.
    pub numerator: i32,
    /// The positive denominator.
    pub denominator: u32,
}

impl MusicalTimeDelta {
    /// Creates and reduces a signed musical delta.
    ///
    /// # Errors
    ///
    /// Returns an error when the denominator is zero.
    pub fn new(numerator: i32, denominator: u32) -> Result<Self, DomainError> {
        if denominator == 0 {
            return Err(invalid_value("time delta denominator must be positive"));
        }
        if numerator == 0 {
            return Ok(Self {
                numerator: 0,
                denominator: 1,
            });
        }
        let divisor = gcd_u128(
            u128::from(numerator.unsigned_abs()),
            u128::from(denominator),
        );
        let numerator = i64::from(numerator) / i64::try_from(divisor).expect("gcd fits i64");
        let denominator =
            u32::try_from(u128::from(denominator) / divisor).expect("reduced denominator fits u32");
        Ok(Self {
            numerator: i32::try_from(numerator).expect("reduced numerator fits i32"),
            denominator,
        })
    }
}

impl fmt::Display for MusicalTimeDelta {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:+}/{}", self.numerator, self.denominator)
    }
}

impl FromStr for MusicalTimeDelta {
    type Err = DomainError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        let (numerator, denominator) = value
            .split_once('/')
            .ok_or_else(|| invalid_value("time delta must use numerator/denominator notation"))?;
        let numerator = numerator
            .trim()
            .parse::<i32>()
            .map_err(|_| invalid_value("time delta numerator must be an integer"))?;
        let denominator = denominator
            .trim()
            .parse::<u32>()
            .map_err(|_| invalid_value("time delta denominator must be a positive integer"))?;
        Self::new(numerator, denominator)
    }
}

impl Serialize for MusicalTimeDelta {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MusicalTimeDelta {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

impl schemars::JsonSchema for MusicalTimeDelta {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "MusicalTimeDelta".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^\s*[+-]?[0-9]+\s*/\s*\+?[0-9]+\s*$",
            "description": "A signed whole-note fraction used to move musical events."
        })
    }
}

impl ProjectTimebase {
    /// Generates bar-aligned grid boundaries for a half-open tick range.
    ///
    /// The first and last boundaries are the supplied range endpoints. Interior
    /// boundaries are rounded independently so fractional tick widths do not
    /// accumulate error. A meter change starts a new bar and grid.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid input, grid cells shorter than one tick,
    /// arithmetic overflow, or more than `max_cells` cells.
    pub fn musical_grid_boundaries(
        &self,
        start: TimelineTick,
        end: TimelineTick,
        grid: MusicalDuration,
        max_cells: usize,
    ) -> Result<Vec<TimelineTick>, DomainError> {
        self.validate_musical_clock()?;
        let grid = MusicalDuration::new(grid.numerator, grid.denominator)?;
        if end.0 <= start.0 || max_cells == 0 {
            return Err(invalid_value("grid range must be positive"));
        }
        let whole = u128::from(self.ppq) * 4;
        let grid_numerator = whole * u128::from(grid.numerator);
        let grid_denominator = u128::from(grid.denominator);
        if grid_numerator < grid_denominator {
            return Err(invalid_value("grid resolves to zero-width ticks"));
        }

        let mut boundaries = vec![start];
        let mut cursor = start.0;
        while cursor < end.0 {
            let (segment_start, _, signature, segment_end) =
                self.signature_segment(Some(cursor), None)?;
            let meter_denominator = u128::from(signature.denominator);
            let bar_numerator = whole * u128::from(signature.numerator);
            let denominator = meter_denominator * grid_denominator;
            let bar_units = bar_numerator * grid_denominator;
            let step_units = grid_numerator * meter_denominator;
            let local_cursor = u128::from(cursor - segment_start);
            // Include the preceding bar when its rounded end coincides with
            // the cursor, then advance using exact rational boundaries.
            let mut bar = (local_cursor * meter_denominator / bar_numerator).saturating_sub(1);
            loop {
                let bar_start = bar
                    .checked_mul(bar_units)
                    .ok_or_else(|| invalid_value("grid position is too large"))?;
                let bar_end = bar_start
                    .checked_add(bar_units)
                    .ok_or_else(|| invalid_value("grid position is too large"))?;
                let segment_limit = segment_end.unwrap_or(end.0).min(end.0);
                let limit_units = u128::from(segment_limit - segment_start) * denominator;
                if bar_start >= limit_units {
                    break;
                }
                let cursor_units = local_cursor * denominator;
                let mut index = cursor_units.saturating_sub(bar_start) / step_units;
                index = index.saturating_sub(1);
                loop {
                    let point = index
                        .checked_mul(step_units)
                        .and_then(|offset| bar_start.checked_add(offset))
                        .ok_or_else(|| invalid_value("grid position is too large"))?;
                    if point >= bar_end || point >= limit_units {
                        break;
                    }
                    let tick = u128::from(segment_start) + round_fraction(point, denominator);
                    let tick = u64::try_from(tick)
                        .map_err(|_| invalid_value("grid position is too large"))?;
                    if tick == segment_limit && segment_limit < end.0 {
                        return Err(invalid_value("grid resolves to zero-width ticks"));
                    }
                    if tick > cursor && tick < segment_limit {
                        if boundaries.last().is_some_and(|last| last.0 == tick) {
                            return Err(invalid_value("grid resolves to zero-width ticks"));
                        }
                        boundaries.push(TimelineTick(tick));
                        if boundaries.len() > max_cells {
                            return Err(invalid_value(
                                "grid has too many cells; shorten the range or use a coarser grid",
                            ));
                        }
                    }
                    index += 1;
                }
                bar += 1;
            }
            if let Some(next) = segment_end.filter(|next| *next < end.0) {
                if next > start.0 {
                    if boundaries.last().is_some_and(|last| last.0 == next) {
                        return Err(invalid_value("grid resolves to zero-width ticks"));
                    }
                    boundaries.push(TimelineTick(next));
                    if boundaries.len() > max_cells {
                        return Err(invalid_value(
                            "grid has too many cells; shorten the range or use a coarser grid",
                        ));
                    }
                }
                cursor = next;
            } else {
                break;
            }
        }
        boundaries.push(end);
        Ok(boundaries)
    }

    /// Converts a project-wide bar/beat position to an absolute timeline tick.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase or position is invalid, or when the
    /// resulting tick cannot be represented.
    pub fn musical_position_to_tick(
        &self,
        position: MusicalPosition,
    ) -> Result<TimelineTick, DomainError> {
        let position = MusicalPosition::new(position.bar, position.beat, position.offset)?;
        let target_bar = u64::from(position.bar - 1);
        let (start_tick, start_bar, signature, next_tick) =
            self.signature_segment(None, Some(target_bar))?;
        let whole_note_ticks = u128::from(self.ppq) * 4;
        if position.beat > u32::from(signature.numerator) {
            return Err(invalid_value("position beat is outside the time signature"));
        }
        let beats = u128::from(target_bar - start_bar) * u128::from(signature.numerator)
            + u128::from(position.beat - 1);
        let fraction_denominator = u128::from(position.offset.denominator);
        let local = round_fraction(
            whole_note_ticks
                * (beats * fraction_denominator + u128::from(position.offset.numerator)),
            u128::from(signature.denominator) * fraction_denominator,
        );
        let tick = u64::try_from(u128::from(start_tick) + local)
            .map_err(|_| invalid_value("position is too large"))?;
        if next_tick.is_some_and(|end| tick >= end) {
            return Err(invalid_value(
                "position lies in a bar truncated by a time signature change",
            ));
        }
        Ok(TimelineTick(tick))
    }

    /// Converts an absolute tick using the meter effective at that position.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase is invalid or the position cannot be
    /// represented.
    pub fn tick_to_musical_position(
        &self,
        tick: TimelineTick,
    ) -> Result<MusicalPosition, DomainError> {
        let (start_tick, start_bar, signature, _) = self.signature_segment(Some(tick.0), None)?;
        let whole_note_ticks = u128::from(self.ppq) * 4;
        let delta = u128::from(tick.0 - start_tick) * u128::from(signature.denominator);
        let beats = delta / whole_note_ticks;
        let bar = u128::from(start_bar) + beats / u128::from(signature.numerator);
        let remainder = delta % whole_note_ticks;
        let divisor = gcd_u128(remainder, whole_note_ticks);
        let offset_numerator = u32::try_from(remainder / divisor)
            .map_err(|_| invalid_value("position offset is too large"))?;
        let offset_denominator = u32::try_from(whole_note_ticks / divisor)
            .map_err(|_| invalid_value("position offset is too large"))?;
        let beat = u32::try_from(beats % u128::from(signature.numerator))
            .ok()
            .and_then(|beat| beat.checked_add(1))
            .ok_or_else(|| invalid_value("position is too large"))?;
        MusicalPosition::new(
            u32::try_from(bar.saturating_add(1)).unwrap_or(u32::MAX),
            beat,
            MusicalFraction::new(offset_numerator, offset_denominator)?,
        )
    }

    fn signature_segment(
        &self,
        tick: Option<u64>,
        bar: Option<u64>,
    ) -> Result<(u64, u64, crate::TimeSignatureChange, Option<u64>), DomainError> {
        self.validate_musical_clock()?;
        let mut signature = self.time_signature_changes[0];
        let mut start_tick = 0;
        let mut start_bar: u64 = 0;
        for next in self.time_signature_changes.iter().skip(1) {
            if next.numerator == signature.numerator && next.denominator == signature.denominator {
                continue;
            }
            let bar_units = u128::from(self.ppq) * 4 * u128::from(signature.numerator);
            let elapsed_units =
                u128::from(next.tick - start_tick) * u128::from(signature.denominator);
            let elapsed_bars = u64::try_from(elapsed_units.div_ceil(bar_units))
                .map_err(|_| invalid_value("position is too large"))?;
            let next_bar = start_bar
                .checked_add(elapsed_bars)
                .ok_or_else(|| invalid_value("position is too large"))?;
            if tick.is_some_and(|t| t < next.tick) || bar.is_some_and(|b| b < next_bar) {
                return Ok((start_tick, start_bar, signature, Some(next.tick)));
            }
            signature = *next;
            start_tick = next.tick;
            start_bar = next_bar;
        }
        Ok((start_tick, start_bar, signature, None))
    }

    /// Converts a whole-note fraction to the nearest positive timeline duration.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase or duration is invalid, when the
    /// result rounds to zero, or when it cannot be represented.
    pub fn musical_duration_to_ticks(&self, duration: MusicalDuration) -> Result<u64, DomainError> {
        let duration = MusicalDuration::new(duration.numerator, duration.denominator)?;
        let whole_note_ticks = u128::from(self.ppq)
            .checked_mul(4)
            .ok_or_else(|| invalid_value("duration is too large"))?;
        let ticks = round_fraction(
            whole_note_ticks * u128::from(duration.numerator),
            u128::from(duration.denominator),
        );
        if ticks == 0 {
            return Err(invalid_value("duration resolves to zero ticks"));
        }
        u64::try_from(ticks).map_err(|_| invalid_value("duration is too large"))
    }

    /// Converts an exact positive timeline duration to its reduced whole-note
    /// fraction.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase is invalid, the duration is zero, or
    /// the reduced fraction cannot be represented by [`MusicalDuration`].
    pub fn ticks_to_musical_duration(
        &self,
        duration_ticks: u64,
    ) -> Result<MusicalDuration, DomainError> {
        self.validate_musical_clock()?;
        if duration_ticks == 0 {
            return Err(invalid_value("duration must be positive"));
        }
        let whole_note_ticks = u128::from(self.ppq)
            .checked_mul(4)
            .ok_or_else(|| invalid_value("duration is too large"))?;
        let duration_ticks = u128::from(duration_ticks);
        let divisor = gcd_u128(duration_ticks, whole_note_ticks);
        let numerator = u32::try_from(duration_ticks / divisor)
            .map_err(|_| invalid_value("duration numerator is too large"))?;
        let denominator = u32::try_from(whole_note_ticks / divisor)
            .map_err(|_| invalid_value("duration denominator is too large"))?;
        MusicalDuration::new(numerator, denominator)
    }

    /// Converts a non-negative whole-note offset to the nearest timeline tick.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase or offset is invalid, or when the
    /// result cannot be represented.
    pub fn musical_offset_to_ticks(&self, offset: MusicalOffset) -> Result<u64, DomainError> {
        let offset = MusicalOffset::new(offset.numerator, offset.denominator)?;
        let whole_note_ticks = u128::from(self.ppq)
            .checked_mul(4)
            .ok_or_else(|| invalid_value("offset is too large"))?;
        let ticks = round_fraction(
            whole_note_ticks * u128::from(offset.numerator),
            u128::from(offset.denominator),
        );
        u64::try_from(ticks).map_err(|_| invalid_value("offset is too large"))
    }

    /// Converts a signed whole-note delta to the nearest timeline tick.
    ///
    /// # Errors
    ///
    /// Returns an error when the timebase or delta is invalid, or when the
    /// result cannot be represented by an `i64`.
    pub fn musical_time_delta_to_ticks(&self, delta: MusicalTimeDelta) -> Result<i64, DomainError> {
        self.validate_musical_clock()?;
        let delta = MusicalTimeDelta::new(delta.numerator, delta.denominator)?;
        let whole_note_ticks = u128::from(self.ppq)
            .checked_mul(4)
            .ok_or_else(|| invalid_value("time delta is too large"))?;
        let ticks = round_fraction(
            whole_note_ticks * u128::from(delta.numerator.unsigned_abs()),
            u128::from(delta.denominator),
        );
        let ticks = i64::try_from(ticks).map_err(|_| invalid_value("time delta is too large"))?;
        Ok(if delta.numerator.is_negative() {
            -ticks
        } else {
            ticks
        })
    }

    fn validate_musical_clock(&self) -> Result<(), DomainError> {
        self.validate()
            .map_err(|_| invalid_value("project timebase is invalid"))
    }
}

fn parse_fraction(value: &str, label: &str) -> Result<MusicalFraction, DomainError> {
    let (numerator, denominator) = value
        .split_once('/')
        .ok_or_else(|| invalid_value(format!("{label} must use numerator/denominator notation")))?;
    MusicalFraction::new(
        parse_u32(numerator, "fraction numerator")?,
        parse_u32(denominator, "fraction denominator")?,
    )
}

fn parse_u32(value: &str, label: &str) -> Result<u32, DomainError> {
    value
        .trim()
        .parse()
        .map_err(|_| invalid_value(format!("{label} must be a non-negative integer")))
}

pub(crate) fn rational_to_ticks(
    timebase: &ProjectTimebase,
    mut numerator: u128,
    mut denominator: u128,
) -> Result<u64, DomainError> {
    if denominator == 0 || timebase.ppq == 0 {
        return Err(DomainError::InvalidMusicalValue(
            "musical timebase is invalid".into(),
        ));
    }
    let fraction_gcd = gcd_u128(numerator, denominator);
    numerator /= fraction_gcd;
    denominator /= fraction_gcd;
    let whole_note_ticks = u128::from(timebase.ppq)
        .checked_mul(4)
        .ok_or_else(|| DomainError::InvalidMusicalValue("pattern offset is too large".into()))?;
    let tick_gcd = gcd_u128(whole_note_ticks, denominator);
    let scaled_numerator = numerator
        .checked_mul(whole_note_ticks / tick_gcd)
        .ok_or_else(|| DomainError::InvalidMusicalValue("pattern offset is too large".into()))?;
    let scaled_denominator = denominator / tick_gcd;
    let rounded = round_fraction(scaled_numerator, scaled_denominator);
    u64::try_from(rounded)
        .map_err(|_| DomainError::InvalidMusicalValue("pattern offset is too large".into()))
}

fn round_fraction(numerator: u128, denominator: u128) -> u128 {
    let whole = numerator / denominator;
    let remainder = numerator % denominator;
    whole + u128::from(remainder >= denominator - remainder)
}

fn gcd(mut left: u32, mut right: u32) -> u32 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left.max(1)
}

pub(crate) fn gcd_u128(mut left: u128, mut right: u128) -> u128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left.max(1)
}

fn invalid_value(message: impl Into<String>) -> DomainError {
    DomainError::InvalidMusicalValue(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn musical_values_parse_and_normalize() {
        assert_eq!(
            "5:3+2/4".parse::<MusicalPosition>().unwrap().to_string(),
            "5:3+1/2"
        );
        assert_eq!(
            "6/12".parse::<MusicalDuration>().unwrap().to_string(),
            "1/2"
        );
        let fraction: MusicalFraction =
            serde_json::from_str(r#"{"numerator":2,"denominator":4}"#).unwrap();
        assert_eq!(fraction, MusicalFraction::new(1, 2).unwrap());
        assert_eq!(
            serde_json::to_string(&fraction).unwrap(),
            r#"{"numerator":1,"denominator":2}"#
        );
    }

    #[test]
    fn signed_time_delta_uses_project_ppq_and_symmetric_rounding() {
        let timebase = ProjectTimebase::default();
        assert_eq!(
            "+2/96".parse::<MusicalTimeDelta>().unwrap().to_string(),
            "+1/48"
        );
        assert_eq!(
            timebase
                .musical_time_delta_to_ticks("+1/48".parse().unwrap())
                .unwrap(),
            80
        );
        assert_eq!(
            timebase
                .musical_time_delta_to_ticks("-1/48".parse().unwrap())
                .unwrap(),
            -80
        );

        let ppq = ProjectTimebase {
            ppq: 480,
            ..timebase
        };
        assert_eq!(
            ppq.musical_time_delta_to_ticks("+1/48".parse().unwrap())
                .unwrap(),
            40
        );
    }

    #[test]
    fn position_conversion_uses_the_project_meter() {
        let timebase = ProjectTimebase::default();
        assert_eq!(
            timebase
                .musical_position_to_tick("5:3+1/2".parse().unwrap())
                .unwrap(),
            TimelineTick(17_760)
        );
        assert_eq!(
            timebase
                .tick_to_musical_position(TimelineTick(17_760))
                .unwrap(),
            "5:3+1/2".parse().unwrap()
        );

        let three_four = ProjectTimebase {
            time_signature_changes: vec![crate::TimeSignatureChange {
                tick: 0,
                numerator: 3,
                denominator: 4,
            }],
            ..timebase.clone()
        };
        assert_eq!(
            three_four
                .musical_position_to_tick("2:1".parse().unwrap())
                .unwrap(),
            TimelineTick(2_880)
        );

        let five_four = ProjectTimebase {
            time_signature_changes: vec![crate::TimeSignatureChange {
                tick: 0,
                numerator: 5,
                denominator: 4,
            }],
            ..timebase.clone()
        };
        assert_eq!(
            five_four
                .musical_position_to_tick("2:1".parse().unwrap())
                .unwrap(),
            TimelineTick(4_800)
        );

        let seven_eight = ProjectTimebase {
            time_signature_changes: vec![crate::TimeSignatureChange {
                tick: 0,
                numerator: 7,
                denominator: 8,
            }],
            ..timebase.clone()
        };
        assert_eq!(
            seven_eight
                .musical_position_to_tick("2:1".parse().unwrap())
                .unwrap(),
            TimelineTick(3_360)
        );
    }

    #[test]
    fn fractional_notated_beats_use_the_project_ppq_without_truncation() {
        let timebase = ProjectTimebase {
            ppq: 3,
            time_signature_changes: vec![crate::TimeSignatureChange {
                tick: 0,
                numerator: 7,
                denominator: 8,
            }],
            ..ProjectTimebase::default()
        };
        assert_eq!(
            timebase
                .tick_to_musical_position(TimelineTick(1))
                .unwrap()
                .to_string(),
            "1:1+2/3"
        );
        assert_eq!(
            timebase
                .musical_position_to_tick("1:1+2/3".parse().unwrap())
                .unwrap(),
            TimelineTick(1)
        );
        assert_eq!(
            timebase
                .musical_position_to_tick("2:1".parse().unwrap())
                .unwrap(),
            TimelineTick(11)
        );
    }

    #[test]
    fn grid_aligns_each_bar_and_meter_change_without_rounding_drift() {
        let timebase = ProjectTimebase {
            ppq: 5,
            tempo_changes: vec![
                crate::TempoChange {
                    tick: 0,
                    bpm: 120.0,
                },
                crate::TempoChange {
                    tick: 11,
                    bpm: 90.0,
                },
            ],
            time_signature_changes: vec![
                crate::TimeSignatureChange {
                    tick: 0,
                    numerator: 3,
                    denominator: 8,
                },
                crate::TimeSignatureChange {
                    tick: 20,
                    numerator: 4,
                    denominator: 4,
                },
            ],
        };
        let grid = "1/8".parse().unwrap();
        let boundaries = timebase
            .musical_grid_boundaries(TimelineTick(3), TimelineTick(27), grid, 20)
            .unwrap();
        assert_eq!(
            boundaries.iter().map(|tick| tick.0).collect::<Vec<_>>(),
            [3, 5, 8, 10, 13, 15, 18, 20, 23, 25, 27]
        );
        assert!(
            timebase
                .musical_grid_boundaries(TimelineTick(3), TimelineTick(27), grid, 9)
                .is_err()
        );
        assert!(
            timebase
                .musical_grid_boundaries(
                    TimelineTick(0),
                    TimelineTick(10),
                    "1/21".parse().unwrap(),
                    100
                )
                .is_err()
        );
        let coarse = timebase
            .musical_grid_boundaries(
                TimelineTick(0),
                TimelineTick(20),
                "1/4".parse().unwrap(),
                20,
            )
            .unwrap();
        assert_eq!(
            coarse.iter().map(|tick| tick.0).collect::<Vec<_>>(),
            [0, 5, 8, 13, 15, 20]
        );
        let standard = ProjectTimebase::default();
        let start = standard
            .musical_position_to_tick("20:1".parse().unwrap())
            .unwrap();
        let end = standard
            .musical_position_to_tick("20:2".parse().unwrap())
            .unwrap();
        let sixteenths = standard
            .musical_grid_boundaries(start, end, "1/16".parse().unwrap(), 4)
            .unwrap();
        assert_eq!(
            standard
                .tick_to_musical_position(sixteenths[1])
                .unwrap()
                .to_string(),
            "20:1+1/4"
        );
    }

    #[test]
    fn duration_conversion_rounds_only_at_the_tick_boundary() {
        let timebase = ProjectTimebase::default();
        assert_eq!(
            timebase
                .musical_duration_to_ticks("1/12".parse().unwrap())
                .unwrap(),
            320
        );
        assert_eq!(
            timebase
                .musical_duration_to_ticks("1/1921".parse().unwrap())
                .unwrap(),
            2
        );
    }

    #[test]
    fn tick_durations_round_trip_as_reduced_whole_note_fractions() {
        let timebase = ProjectTimebase::default();
        for (ticks, expected) in [(960, "1/4"), (480, "1/8"), (1_440, "3/8")] {
            let duration = timebase.ticks_to_musical_duration(ticks).unwrap();
            assert_eq!(duration.to_string(), expected);
            assert_eq!(timebase.musical_duration_to_ticks(duration).unwrap(), ticks);
        }
    }

    #[test]
    fn invalid_musical_values_are_rejected() {
        assert!("0:1".parse::<MusicalPosition>().is_err());
        assert!("1:5".parse::<MusicalPosition>().is_ok());
        assert!("1:1+1/1".parse::<MusicalPosition>().is_err());
        assert!("0/4".parse::<MusicalDuration>().is_err());
        assert!(
            ProjectTimebase::default()
                .musical_position_to_tick(MusicalPosition {
                    bar: 0,
                    beat: 1,
                    offset: MusicalFraction::default(),
                })
                .is_err()
        );
        assert!(
            ProjectTimebase::default()
                .musical_duration_to_ticks(MusicalDuration {
                    numerator: 1,
                    denominator: 0,
                })
                .is_err()
        );
        assert!(
            ProjectTimebase {
                tempo_changes: Vec::new(),
                ..ProjectTimebase::default()
            }
            .tick_to_musical_position(TimelineTick(0))
            .is_err()
        );
    }

    #[test]
    fn schemas_accept_the_musical_time_strings_serde_accepts() {
        // Arrange
        assert_schema_matches_serde::<MusicalPosition>(&[
            ("5:3+1/2", true),
            (" 5 : 3 + 1 / 2 ", true),
            ("+5:3++1/+2", true),
            ("5:+3", false),
            ("+5:+3++1/+2", false),
            ("1:1", true),
            ("5:3+", false),
            ("5:3+1/2/3", false),
            ("5-3", false),
            ("a:b", false),
        ]);
        assert_schema_matches_serde::<MusicalDuration>(&[
            ("1/8", true),
            (" 1 / 8 ", true),
            ("+1/+8", true),
            ("01/08", true),
            ("1", false),
            ("1/8/2", false),
            ("a/8", false),
        ]);
        assert_schema_matches_serde::<MusicalOffset>(&[
            ("0/1", true),
            (" 1 / 4 ", true),
            ("1/8x", false),
            ("-1/8", false),
        ]);
        assert_schema_matches_serde::<MusicalTimeDelta>(&[
            ("-1/4", true),
            ("+1/4", true),
            (" 1 / 4 ", true),
            ("-1/+4", true),
            ("1", false),
            ("- 1/4", false),
            ("1/-4", false),
            ("--1/4", false),
        ]);
    }

    fn assert_schema_matches_serde<T>(cases: &[(&str, bool)])
    where
        T: serde::de::DeserializeOwned + schemars::JsonSchema,
    {
        let schema = schemars::schema_for!(T).to_value();
        for (value, expected) in cases {
            let value = serde_json::json!(value);
            assert_eq!(
                serde_json::from_value::<T>(value.clone()).is_ok(),
                *expected,
                "serde result for {value}: {schema}"
            );
            assert_eq!(
                jsonschema::is_valid(&schema, &value),
                *expected,
                "schema result for {value}: {schema}"
            );
        }
    }
}
