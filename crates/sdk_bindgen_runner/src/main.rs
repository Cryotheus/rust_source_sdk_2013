use anyhow::Context;
use clap::{Arg, ArgMatches, Command, value_parser};
use log::{LevelFilter, error, info};
use serde_json::json;
use source_sdk_2013_bindgen::SupportedTarget;
use std::path::PathBuf;
use std::process::ExitCode;

fn command() -> Command {
	Command::new("Rust Source SDK 2013 Bindgen Runner")
		.version(env!("CARGO_PKG_VERSION"))
		.about(env!("CARGO_PKG_DESCRIPTION"))
		.arg(
			Arg::new("message-format")
				.long("message-format")
				.value_parser(["human", "ndjson"])
				.default_value("human")
				.help("Format of runner diagnostics on stderr"),
		)
		.arg(
			Arg::new("manifest-dir")
				.long("manifest-dir")
				.env("CARGO_MANIFEST_DIR")
				.required(true)
				.help("Platform crate whose src/generated tree will be updated")
				.value_parser(value_parser!(PathBuf)),
		)
		.arg(
			Arg::new("target")
				.long("target")
				.short('t')
				.value_parser(value_parser!(SupportedTarget)),
		)
		.arg(
			Arg::new("dotenv")
				.long("dotenv")
				.value_parser(value_parser!(PathBuf)),
		)
}

fn generate(args: &ArgMatches) -> anyhow::Result<()> {
	let dotenv = args.get_one::<PathBuf>("dotenv");
	let loaded = match dotenv {
		Some(path) => dotenvy::from_path(path),
		None => dotenvy::dotenv().map(|_| ()),
	};
	match loaded {
		Ok(()) => {}
		Err(error) if dotenv.is_none() && error.not_found() => {}

		// The original parse error includes the entire line, possibly a credential.
		Err(dotenvy::Error::LineParse(_, index)) => {
			anyhow::bail!("invalid dotenv entry at character {index}");
		}

		Err(error) => return Err(error).context("could not load dotenv file"),
	}

	let supported_target = match args.get_one::<SupportedTarget>("target") {
		Some(&target) => target,
		None => SupportedTarget::from_env().or_else(|_| SupportedTarget::from_host())?,
	};

	// UNWRAP: clap requires a platform crate directory.
	let manifest_dir = args.get_one::<PathBuf>("manifest-dir").unwrap();
	let manifest_dir = manifest_dir.canonicalize().with_context(|| {
		format!(
			"could not resolve platform crate directory {}",
			manifest_dir.display()
		)
	})?;

	let builder = source_sdk_2013_bindgen::Builder::new().build()?;
	let bindings = builder.generate_for(supported_target)?;
	let bindings_dir = manifest_dir.join("src").join("generated");

	// The SDK is supplied outside this Cargo workspace, so Cargo cannot infer
	// which headers affect the generated modules from package dependencies.
	// Ignore the synthetic in-memory bridge name and track every real header
	// observed by bindgen's include callbacks.
	for included_file in bindings
		.included_files()
		.iter()
		.filter(|path| path.is_file())
	{
		println!("cargo:rerun-if-changed={}", included_file.display());
	}

	info!("Writing bindings to {bindings_dir:?}");
	bindings.write(bindings_dir)?;
	Ok(())
}

fn main() -> ExitCode {
	let parsed = command().try_get_matches();
	let ndjson = match &parsed {
		Ok(args) => args
			.get_one::<String>("message-format")
			.is_some_and(|format| format == "ndjson"),

		Err(error) if !error.use_stderr() => error.exit(),
		Err(_) => requested_ndjson(),
	};

	// UNWRAP: No other logger is set.
	fern::Dispatch::new()
		.format(move |out, args, record| {
			if ndjson {
				let line = json!({
					"level": record.level().as_str().to_ascii_lowercase(),
					"target": record.target(),
					"message": args.to_string(),
				});
				out.finish(format_args!("{line}"));
			} else {
				out.finish(format_args!("[{}] {args}", record.level()));
			}
		})
		.chain(std::io::stderr())
		.level(LevelFilter::Off)
		.level_for("source_sdk_2013_bindgen", LevelFilter::Trace)
		.level_for(env!("CARGO_CRATE_NAME"), LevelFilter::Info)
		.apply()
		.unwrap();

	let args = match parsed {
		Ok(args) => args,

		Err(error) => {
			error!("{error}");
			return ExitCode::from(2);
		}
	};

	match generate(&args) {
		Ok(()) => ExitCode::SUCCESS,

		Err(error) => {
			error!("{error:#}");
			ExitCode::FAILURE
		}
	}
}

/// A failed parse leaves no ArgMatches to inspect for the error format.
fn requested_ndjson() -> bool {
	let mut format_value = false;
	for arg in std::env::args_os().skip(1).take_while(|arg| arg != "--") {
		if arg == "--message-format=ndjson" || (format_value && arg == "ndjson") {
			return true;
		}
		format_value = arg == "--message-format";
	}
	false
}
