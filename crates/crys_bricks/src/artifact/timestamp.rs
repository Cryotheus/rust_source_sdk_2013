use crate::config::{Profile, RequireVarError};
use jiff::{Timestamp, tz::Offset};
use std::fmt::{Display, Formatter};

/// Formats the current UTC date, adding the hour and minute for non-release builds.
#[derive(Debug, Clone)]
pub struct TimestampFmt {
	pub profile: Profile,
}

impl TimestampFmt {
	#[doc(alias("new"))]
	pub fn from_env() -> Result<Self, RequireVarError> {
		let profile = Profile::from_env()?;

		Ok(Self { profile })
	}
}

impl Display for TimestampFmt {
	fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
		let time = Offset::UTC.to_datetime(Timestamp::now());
		let day = time.day();
		let month = time.month();
		let year = time.year();

		if self.profile.is_release() {
			write!(f, "{month:02}/{day:02}/{year:04}")
		} else {
			write!(
				f,
				"{month:02}/{day:02}/{year:04} at {}:{:02}",
				time.hour(),
				time.minute()
			)
		}
	}
}
