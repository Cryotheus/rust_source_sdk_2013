//! A hook on the files the server's clients send it, or refuse to send.
//!
//! A server asks a client's game for one of its files with
//! [`NetChannel::request_file`]. The game answers through the channel, and
//! the engine reports the answer to the client's object: through
//! `INetChannelHandler::FileReceived`, once it wrote the file under the
//! server's `download` search path, or through `FileDenied`. The hook
//! patches both methods on the class of the engine's clients, so the
//! callback gets each answer with its client, after the engine's own method
//! ran.
//!
//! [`files`] says what an answer is worth, since its path and request number
//! are the client's own words, and which requests get no answer.
//!
//! # When to install
//!
//! The engine creates its client objects as players first connect, bots
//! included, so installing fails with [`HookTargetError::NotReady`] until one
//! has. Try again, such as each frame, until it succeeds. The clients' class
//! lasts as long as the engine. The hook stops calling back while the plugin
//! is paused and when it unloads, and Metamod removes it after unloading the
//! plugin.
//!
//! # SourceTV's spectators
//!
//! SourceTV's spectators are clients of SourceTV's own server, of another
//! class, whose files the engine writes into the same `download` path, so a
//! hook of their own covers them ([`MetamodApi::hook_spectator_files`]). The
//! callback can tell their answers by [`ClientFile::spectator`]. SourceTV's
//! server creates its client objects as spectators first connect, so
//! installing fails with [`HookTargetError::NotReady`] while SourceTV does
//! not run, and until someone has watched it. Try again, such as each frame,
//! until it succeeds.
//!
//! # What gets through
//!
//! An answer that arrives while the plugin is paused, or after it unloads,
//! reaches no callback, and a file received then stays under the `download`
//! path. A file the first spectator sends before the frame after it
//! connects can reach SourceTV's server before the hook of spectators can be
//! installed, and pass unseen. With Metamod 2.0,
//! when a method is already detoured by another plugin, KHook adds the hook
//! from its worker thread, so the answers just after an install can pass
//! unseen.
//!
//! [`NetChannel::request_file`]: source_sdk_2013::net::NetChannel::request_file
//! [`files`]: source_sdk_2013::net::files

#[cfg(test)]
#[path = "../tests/hooks/client_file.rs"]
mod tests;

use crate::MetamodApi;

use crate::hook::{
	Handler, HookAction, HookCall, HookError, HookId, HookTarget, HookTiming, VirtualFunction,
};

use source_sdk_2013::net::files::{
	ClientFile, FileAnswer, hook_target, route_file, spectator_hook_target,
};

use source_sdk_2013::net::incoming::HookTargetError;

use source_sdk_2013::raw::net::files::{
	FILE_DENIED_SLOT, FILE_RECEIVED_SLOT, FileTransferFn as FileTransfer,
};

use source_sdk_2013::{Server, ServerBinding, sys};
use std::cell::Cell;
use std::ptr::NonNull;

/// Learns of a client's answer about a file. A panic is caught.
pub type ClientFileFn = for<'a, 's> fn(Server<'s>, ClientFile<'a, 's>);

/// The routes of the two methods of one class of clients, with the function
/// each one's hook patches.
type FileRoutes = [(&'static FileRoute, VirtualFunction<FileTransfer>); 2];

/// `INetChannelHandler::FileDenied`, in an `IClient`'s vtable.
const FILE_DENIED: VirtualFunction<FileTransfer> = VirtualFunction::new(FILE_DENIED_SLOT);

/// `INetChannelHandler::FileReceived`, in an `IClient`'s vtable.
const FILE_RECEIVED: VirtualFunction<FileTransfer> = VirtualFunction::new(FILE_RECEIVED_SLOT);

/// The routes of the methods of the game server's clients, with the function
/// each one's hook patches.
const PLAYER_ROUTES: FileRoutes = [(&RECEIVED, FILE_RECEIVED), (&DENIED, FILE_DENIED)];

/// The routes of the methods of SourceTV's spectators, with the function each
/// one's hook patches.
const SPECTATOR_ROUTES: FileRoutes = [
	(&SPECTATOR_RECEIVED, FILE_RECEIVED),
	(&SPECTATOR_DENIED, FILE_DENIED),
];

static DENIED: FileRoute = FileRoute::new(FileAnswer::Denied, false);
static RECEIVED: FileRoute = FileRoute::new(FileAnswer::Received, false);
static SPECTATOR_DENIED: FileRoute = FileRoute::new(FileAnswer::Denied, true);
static SPECTATOR_RECEIVED: FileRoute = FileRoute::new(FileAnswer::Received, true);

/// Why the hook on clients' answers about files could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum ClientFileHookError {
	/// The engine's clients could not be found, or are not laid out as the
	/// hook expects. [`HookTargetError::NotReady`] means the engine has no
	/// client object yet; see the
	/// [module documentation](crate::hooks::client_file#when-to-install).
	#[error(transparent)]
	Target(#[from] HookTargetError),

	/// Metamod refused the hook. [`HookError::AlreadyInstalled`] means the
	/// clients' class is already hooked, which callers installing on every
	/// level start can ignore.
	#[error(transparent)]
	Hook(#[from] HookError),
}

/// The callback the hook of one of the two methods runs, with the hook.
struct FileRoute {
	/// What a call of the route's method says the client did.
	answer: FileAnswer,

	/// Whether the route's clients are SourceTV's spectators.
	spectator: bool,

	routed: Cell<Option<RoutedFiles>>,
}

impl FileRoute {
	const fn new(answer: FileAnswer, spectator: bool) -> Self {
		Self {
			answer,
			spectator,
			routed: Cell::new(None),
		}
	}

	/// Whether the route's hook is installed, for this load of the plugin.
	fn installed(&self, api: MetamodApi<'_>) -> bool {
		self.routed
			.get()
			.is_some_and(|routed| api.has_hook(routed.hook))
	}
}

impl Handler<FileTransfer> for FileRoute {
	fn call(&self, call: &HookCall<'_, FileTransfer>) -> HookAction<()> {
		let (path, request) = call.args();

		let (Some(routed), Some(client), Some(path)) = (
			self.routed.get(),
			NonNull::new(call.this()),
			NonNull::new(path.cast_mut()),
		) else {
			return HookAction::Ignore;
		};

		// SAFETY: The hook runs after the route's method of the vtable
		// `hook_target` found, the clients', or of the one
		// `spectator_hook_target` found for a spectator's route, on the main
		// thread, with the engine's client and arguments. Panics are caught
		// inside.
		unsafe {
			route_file(
				&routed.binding,
				client,
				path,
				request,
				self.answer,
				self.spectator,
				routed.callback,
			);
		}

		HookAction::Ignore
	}
}

// SAFETY: Installation requires a main-thread MetamodApi; the hook dispatcher
// calls handlers only on that thread.
unsafe impl Sync for FileRoute {}

#[derive(Clone, Copy)]
struct RoutedFiles {
	binding: ServerBinding,
	callback: ClientFileFn,
	hook: HookId,
}

impl MetamodApi<'_> {
	/// Runs `callback` for each file one of the game server's clients sent the
	/// server, and for each one refused; see the
	/// [module documentation](crate::hooks::client_file).
	///
	/// This hooks `INetChannelHandler::FileReceived` and `FileDenied` after
	/// the call, on the class of the game server's clients, which
	/// [`hook_target`] finds and checks. The engine creates its client objects
	/// as players first connect, so this fails with
	/// [`HookTargetError::NotReady`] until someone has. Installing again while
	/// the hook is installed returns [`HookError::AlreadyInstalled`].
	pub fn hook_client_files(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: ClientFileFn,
	) -> Result<(), ClientFileHookError> {
		if installed(self, &PLAYER_ROUTES) {
			return Err(HookError::AlreadyInstalled.into());
		}

		let client = hook_target(server)?;

		// SAFETY: `hook_target` checked that the client is one of the game
		// server's, whose class lasts as long as the engine.
		Ok(unsafe { self.install_client_files(&PLAYER_ROUTES, client, binding, callback) }?)
	}

	/// Runs `callback` for each file one of SourceTV's spectators sent the
	/// server, and for each one refused, as [`Self::hook_client_files`] does
	/// for the game server's clients; see the
	/// [module documentation](crate::hooks::client_file#sourcetvs-spectators).
	///
	/// This hooks the two methods on the class of SourceTV's spectators, which
	/// [`spectator_hook_target`] finds and checks. SourceTV's server creates
	/// its client objects as spectators first connect, so this fails with
	/// [`HookTargetError::NotReady`] while SourceTV does not run and until
	/// someone has watched it. Installing again while the hook is installed
	/// returns [`HookError::AlreadyInstalled`].
	pub fn hook_spectator_files(
		self,
		server: Server<'_>,
		binding: ServerBinding,
		callback: ClientFileFn,
	) -> Result<(), ClientFileHookError> {
		if installed(self, &SPECTATOR_ROUTES) {
			return Err(HookError::AlreadyInstalled.into());
		}

		let client = spectator_hook_target(server)?;

		// SAFETY: `spectator_hook_target` checked that the client is one of
		// SourceTV's spectators, whose class lasts as long as the engine.
		Ok(unsafe { self.install_client_files(&SPECTATOR_ROUTES, client, binding, callback) }?)
	}

	/// Hooks `FileReceived` and `FileDenied` on the class of `client`, for
	/// `routes`.
	///
	/// # Safety
	///
	/// `client` must be the `IClient` base of a live client of the engine's,
	/// which [`confirm_client`] accepted for [`PLAYER_ROUTES`], or
	/// [`confirm_spectator`] for [`SPECTATOR_ROUTES`], and its vtable must hold
	/// functions of the signature [`FileTransfer`] at [`FILE_RECEIVED_SLOT`]
	/// and [`FILE_DENIED_SLOT`], until Metamod unloads the plugin.
	///
	/// [`confirm_client`]: source_sdk_2013::raw::net::files::confirm_client
	/// [`confirm_spectator`]: source_sdk_2013::raw::net::files::confirm_spectator
	unsafe fn install_client_files(
		self,
		routes: &FileRoutes,
		client: NonNull<sys::IClient>,
		binding: ServerBinding,
		callback: ClientFileFn,
	) -> Result<(), HookError> {
		if installed(self, routes) {
			return Err(HookError::AlreadyInstalled);
		}

		let mut hooks = [None; 2];

		for ((route, function), hook) in routes.iter().zip(&mut hooks) {
			// SAFETY: As the caller promises; a `MetamodApi` only exists on the
			// main thread.
			let added = unsafe {
				self.add_hook(
					*function,
					HookTarget::class_of(client),
					HookTiming::Post,
					*route,
				)
			};

			match added {
				Ok(added) => *hook = Some(added),

				Err(error) => {
					for hook in hooks.into_iter().flatten() {
						self.remove_hook(hook);
					}

					return Err(error);
				}
			}
		}

		for ((route, _), hook) in routes.iter().zip(hooks.into_iter().flatten()) {
			route.routed.set(Some(RoutedFiles {
				binding,
				callback,
				hook,
			}));
		}

		Ok(())
	}
}

/// Whether the hooks of `routes` are installed, for this load of the plugin.
fn installed(api: MetamodApi<'_>, routes: &FileRoutes) -> bool {
	routes.iter().any(|(route, _)| route.installed(api))
}
