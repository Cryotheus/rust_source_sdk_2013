//! Tests of the tick lag compensation takes a player to have seen others at.

use super::target_tick;

/// TF2's default tick interval, 66.67 ticks a second.
const INTERVAL: f32 = 0.015;

#[test]
fn a_command_far_out_of_step_goes_by_the_latency_and_lerp() {
	// The command claims a tick 2 s old: 7 lerp ticks and 50 ms out make 150
	// ms, 10 ticks.
	assert_eq!(target_tick(1000, INTERVAL, 870, 0.05, 0.1, 1.0), 990);
}

#[test]
fn a_command_in_step_with_the_latency_goes_by_its_own_tick_less_the_lerp_ticks() {
	// 50 ms out, 100 ms of lerp (7 ticks): the command's tick, 4 ticks after the
	// player saw the others, agrees with 150 ms within 200 ms.
	assert_eq!(target_tick(1000, INTERVAL, 996, 0.05, 0.1, 1.0), 989);
}

#[test]
fn the_correction_is_capped_at_the_max_unlag() {
	// 2 s out, capped at 1 s: 67 ticks.
	assert_eq!(target_tick(1000, INTERVAL, 0, 2.0, 0.1, 1.0), 933);
}
