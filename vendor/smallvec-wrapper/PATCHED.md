# Shared getifs dependency

Both deployers use the local IPv4 addresses of the best default routes.
Keeping `getifs` preserves its handling of tied routes without probing
other interfaces. Its dependency `smallvec-wrapper` 0.4.1 still selects
the unmaintained `paste` crate.

The Rust source and both licenses here are unchanged from the
[crates.io package](https://crates.io/crates/smallvec-wrapper/0.4.1)
(SHA-256 `5e7ac95ddfb355a82e23e3bdce91b646b847307bb481b1f7bc7f44942461d571`).
The original manifest now sets `publish = false` and aliases
[`pastey`](https://docs.rs/pastey/) as `paste`. This keeps the macro
re-export working for downstream callers.

Remove the two workspace patches and this directory once both deployers
resolve without `paste`. Check with `cargo tree -i paste`, build the deployers
on Windows and Linux, and run their offline tests before dropping the patch.
