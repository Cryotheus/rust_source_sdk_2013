//! Exercise the runner before it touches SDK headers or generated files.

use serde_json::Value;
use std::process::Command;

const RUNNER: &str = env!("CARGO_BIN_EXE_source_sdk_2013_bindgen_runner");

#[test]
fn diagnostics_stay_off_stdout_on_parse_and_setup_errors() {
	// An executable is never a directory, so this path cannot be a real dotenv file.
	let missing = concat!(
		env!("CARGO_BIN_EXE_source_sdk_2013_bindgen_runner"),
		"/.env"
	);
	for (args, status) in [
		(
			[
				"--target",
				"bad\"target\nline",
				"--message-format",
				"ndjson",
			]
			.as_slice(),
			2,
		),
		(
			["--message-format=ndjson", "--dotenv", missing].as_slice(),
			1,
		),
	] {
		let output = Command::new(RUNNER)
			.args(args)
			.arg("--manifest-dir")
			.arg(".")
			.output()
			.unwrap();
		assert_eq!(output.status.code(), Some(status));
		assert!(output.stdout.is_empty());
		let diagnostics = String::from_utf8(output.stderr).unwrap();
		assert_eq!(diagnostics.lines().count(), 1, "{diagnostics}");
		let record: Value = serde_json::from_str(&diagnostics).unwrap();
		assert_eq!(record["level"], "error");
		assert_eq!(record["target"], "source_sdk_2013_bindgen_runner");
		assert!(!record["message"].as_str().unwrap().is_empty());
	}

	let human = Command::new(RUNNER)
		.args(["--manifest-dir", ".", "--dotenv", missing])
		.output()
		.unwrap();
	assert_eq!(human.status.code(), Some(1));
	assert!(human.stdout.is_empty());
	assert!(human.stderr.starts_with(b"[ERROR] "));
}
