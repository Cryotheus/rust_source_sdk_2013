# Bindgen Runner for `rust_source_sdk_2013`

Solely for running [`source_sdk_2013_bindgen`](../sdk_bindgen) as a standalone executable.

**You shouldn't need to run this!**  
**Ready-to-use pre-generated bindings are part of [`source_sdk_2013_sys`](../sdk_sys) already!**

This is for development of `rust_source_sdk_2013` itself,
and is not required for usage of the repository's crates as dependencies in your own project.

## Diagnostics

The [target aliases](../sdk_sys/README.md) accept `--message-format human`
(the default) or `--message-format ndjson`. For example, when deliberately
regenerating the Windows bindings, run `cargo +nightly bind-windows --message-format ndjson`.
Each runner log record on stderr is a JSON object with `level`, `target` and
`message`. Redirect the executable's stderr separately from stdout, which
carries Cargo's `rerun-if-changed` directives. Cargo's own build messages
are separate from the runner's log records.

An explicit `--dotenv PATH` must be readable. With no flag the runner looks
for an optional `.env` in the working directory or its ancestors. A malformed
file stops generation without printing the offending line.

## Why?

Previously, bindings were generated through a `generate-bindings` feature on [`source_sdk_2013_sys`](../sdk_sys),
but doing so presented a few problems:

- It became easy to accidentally re-generate bindings
	- Usage of the `--all-features` flag could trigger the build script to generate bindings
	- Some IDEs would run the build script which also re-generated the bindings
- The output of a build script (`build.rs`) is not displayed during `cargo build` / `cargo check`
	- Generation takes a while, a lack of feedback makes it seem like the build process is hanging
- *and more I forgot throughout the process of migrating away from using a build script*
