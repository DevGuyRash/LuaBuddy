use super::validate_session;
use crate::{
    bridge, log,
    lua::{Context, Result, failure},
};
use jni::objects::{GlobalRef, JObject, JValue};
use jni::{JNIEnv, JavaVM};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
static WATCH: Mutex<Watch> = Mutex::new(Watch {
    pending: None,
    running: false,
});
static WAKE: Condvar = Condvar::new();

struct Watch {
    pending: Option<Request>,
    running: bool,
}

struct Request {
    deadline: Instant,
    loading: Option<GlobalRef>,
    connection: Option<GlobalRef>,
    awaiting_player: bool,
}

impl Watch {
    fn arm(&mut self, now: Instant, timeout: Duration) -> &mut Request {
        let deadline = now + timeout;
        let request = self.pending.get_or_insert(Request {
            deadline,
            loading: None,
            connection: None,
            awaiting_player: false,
        });
        request.deadline = deadline;
        request
    }

    fn cancel(&mut self) -> Option<Request> {
        self.pending.take()
    }

    fn expire(&mut self, now: Instant) -> Option<Request> {
        if self
            .pending
            .as_ref()
            .is_some_and(|request| now >= request.deadline)
        {
            self.pending.take()
        } else {
            None
        }
    }
}

enum Argument {
    Default,
    Cancel,
    Seconds(f64),
    Invalid,
}

impl Argument {
    fn timeout(self) -> Result<Option<Duration>> {
        let seconds = match self {
            Self::Default => 300.0,
            Self::Cancel => return Ok(None),
            Self::Seconds(seconds) if seconds.is_finite() => seconds.clamp(10.0, 1800.0),
            _ => return Err("skipClickToStart expects a finite number of seconds or false".into()),
        };
        Ok(Some(Duration::from_secs_f64(seconds)))
    }
}

pub(super) fn callback<'vm, const EXISTING_PLAYER: bool>(
    env: &mut JNIEnv<'vm>,
    frame: &JObject<'vm>,
    count: i32,
    session_id: u64,
) -> Result<i32> {
    let mut context = Context::current(env)?;
    validate_session(&mut context, session_id)?;
    let result = request(&mut context, frame, count, EXISTING_PLAYER);
    let accepted = context.boolean(result.is_ok())?;
    match result {
        Ok(()) => context.frame_return(frame, &[accepted]),
        Err(error) => {
            let error = context.string(&error)?;
            context.frame_return(frame, &[accepted, error])
        }
    }
}

fn request(
    context: &mut Context<'_, '_>,
    frame: &JObject<'_>,
    count: i32,
    existing_player: bool,
) -> Result<()> {
    let args = context.frame_arguments(frame, count)?;
    let argument = match args.as_slice() {
        [] => Argument::Default,
        [value] if value.is_nil() => Argument::Default,
        [value] => context.jni(|env| {
            let object = value.object();
            if env.is_instance_of(object, "java/lang/Number")? {
                let seconds = env.call_method(object, "doubleValue", "()D", &[])?.d()?;
                Ok(Argument::Seconds(seconds))
            } else if env.is_instance_of(object, "java/lang/Boolean")?
                && !env.call_method(object, "booleanValue", "()Z", &[])?.z()?
            {
                Ok(Argument::Cancel)
            } else {
                Ok(Argument::Invalid)
            }
        })?,
        _ => Argument::Invalid,
    };
    let timeout = argument.timeout()?;
    let connection = if existing_player && timeout.is_some() {
        Some(context.jni(|env| {
            let current = connection(env)?;
            if current.is_null() {
                return Err(jni::errors::Error::NullPtr("active multiplayer connection"));
            }
            env.new_global_ref(current)
        })?)
    } else {
        None
    };
    let mut watch = lock()?;
    if let Some(expired) = watch.expire(Instant::now()) {
        expire(context.env, expired);
    }
    if let Some(timeout) = timeout {
        if !watch.running {
            let vm = context.env.get_java_vm().map_err(|err| err.to_string())?;
            std::thread::Builder::new()
                .name("LuaBuddy Click to Start".into())
                .spawn(move || run(vm))
                .map_err(|err| format!("Start Click to Start watcher: {err}"))?;
            watch.running = true;
        }
        // A plain request covers the next loading screen whatever led to it,
        // so it drops a pending connection's character check and is never
        // narrowed by one; a request for another connection replaces the old.
        let pending = watch.pending.as_ref().map(|r| r.connection.as_ref());
        let replace = match (&connection, pending) {
            (Some(next), Some(Some(current))) => {
                !context.jni(|env| env.is_same_object(next.as_obj(), current.as_obj()))?
            }
            (Some(_), None) => true,
            _ => false,
        };
        if replace && let Some(old) = watch.cancel() {
            revoke(context.env, old);
        }
        let request = watch.arm(Instant::now(), timeout);
        if replace {
            request.connection = connection;
            request.awaiting_player = true;
        } else if !existing_player {
            request.connection = None;
            request.awaiting_player = false;
            // It is for the next loading screen: one that already closed
            // before the watcher noticed must not end it.
            request.loading = None;
        }
        let scope = if request.connection.is_some() {
            ", if the server resumes an existing character"
        } else {
            ""
        };
        log::info(
            "click-to-start.requested",
            format!(
                "Requested Click to Start within {} seconds{scope}",
                timeout.as_secs_f64()
            ),
        )
        .write();
    } else if let Some(request) = watch.cancel() {
        revoke(context.env, request);
        log::info(
            "click-to-start.cancelled",
            "Cancelled the Click to Start request",
        )
        .write();
    }
    WAKE.notify_one();
    Ok(())
}

fn lock() -> Result<MutexGuard<'static, Watch>> {
    WATCH
        .lock()
        .map_err(|_| "Click to Start watcher lock is poisoned".into())
}

fn run(vm: JavaVM) {
    let result = match vm.attach_current_thread_as_daemon() {
        Ok(mut env) => watch(&mut env),
        Err(error) => {
            if let Ok(mut watch) = lock() {
                watch.pending = None;
                watch.running = false;
            }
            Err(format!("Attach Click to Start watcher: {error}"))
        }
    };
    if let Err(error) = result {
        log::warn("click-to-start.failed", error).write();
    }
}

fn watch(env: &mut JNIEnv<'_>) -> Result<()> {
    let mut watch = lock()?;
    loop {
        let now = Instant::now();
        if let Some(request) = watch.expire(now) {
            expire(env, request);
        }
        let Some(request) = watch.pending.as_mut() else {
            watch.running = false;
            return Ok(());
        };
        match env.with_local_frame(16, |env| poll(env, request)) {
            Ok(Poll::Waiting) => {}
            Ok(Poll::LoadingEnded) => {
                watch.pending = None;
                watch.running = false;
                drop(watch);
                log::info(
                    "click-to-start.finished",
                    "The requested loading screen ended",
                )
                .write();
                return Ok(());
            }
            Ok(Poll::ConnectionEnded) => {
                // A click posted on that connection's loading screen must not
                // outlive it. Withdraw it before another request can post one.
                if let Some(request) = watch.cancel() {
                    revoke(env, request);
                }
                watch.running = false;
                drop(watch);
                log::info(
                    "click-to-start.finished",
                    "The request's connection ended or changed, so LuaBuddy stopped pressing Click to Start for it",
                )
                .write();
                return Ok(());
            }
            Err(error) => {
                let error = failure(env, error);
                if let Some(request) = watch.cancel() {
                    revoke(env, request);
                }
                watch.running = false;
                return Err(format!("Watch Click to Start: {error}"));
            }
        }
        let wait = POLL_INTERVAL.min(request.deadline.saturating_duration_since(Instant::now()));
        (watch, _) = WAKE
            .wait_timeout(watch, wait)
            .map_err(|_| "Click to Start watcher lock is poisoned")?;
    }
}

fn expire(env: &mut JNIEnv<'_>, request: Request) {
    revoke(env, request);
    log::info(
        "click-to-start.expired",
        "The Click to Start request expired",
    )
    .write();
}

fn revoke(env: &mut JNIEnv<'_>, request: Request) {
    if let Some(loading) = request.loading
        && let Err(error) = env.with_local_frame(4, |env| {
            env.set_field(loading.as_obj(), "forceDone", "Z", JValue::Bool(0))
        })
    {
        let error = failure(env, error);
        log::warn(
            "click-to-start.failed",
            format!("Clear Click to Start: {error}"),
        )
        .write();
    }
}

fn connection<'a>(env: &mut JNIEnv<'a>) -> jni::errors::Result<JObject<'a>> {
    env.get_static_field(
        "zombie/network/GameClient",
        "connection",
        "Lzombie/core/raknet/UdpConnection;",
    )?
    .l()
}

/// Vanilla chooses the loading queue here for a saved player, or a creation screen for a new one.
pub(super) fn connected(env: &mut JNIEnv<'_>) -> Result<()> {
    let mut watch = lock()?;
    let Some(request) = watch
        .pending
        .as_mut()
        .filter(|request| request.awaiting_player)
    else {
        return Ok(());
    };
    // A request for a connection that has since ended is the watcher's to end.
    let current = env
        .with_local_frame(4, |env| -> jni::errors::Result<bool> {
            let current = connection(env)?;
            match &request.connection {
                Some(expected) => env.is_same_object(&current, expected.as_obj()),
                None => Ok(true),
            }
        })
        .map_err(|error| failure(env, error))?;
    if !current {
        WAKE.notify_one();
        return Ok(());
    }
    let queued = env
        .with_local_frame(8, |env| -> jni::errors::Result<bool> {
            let states = env
                .get_static_field(
                    "zombie/GameWindow",
                    "states",
                    "Lzombie/gameStates/GameStateMachine;",
                )?
                .l()?;
            let next = env
                .get_field(states, "forceNext", "Lzombie/gameStates/GameState;")?
                .l()?;
            Ok(!next.is_null()
                && env.is_instance_of(next, "zombie/gameStates/LoadingQueueState")?)
        })
        .map_err(|error| failure(env, error))?;
    if queued {
        request.awaiting_player = false;
        log::info(
            "click-to-start.confirmed",
            "The server is resuming an existing character",
        )
        .write();
    } else {
        if let Some(request) = watch.cancel() {
            revoke(env, request);
        }
        log::info(
            "click-to-start.cancelled",
            "The server did not resume an existing character",
        )
        .write();
    }
    WAKE.notify_one();
    Ok(())
}

enum Poll {
    Waiting,
    LoadingEnded,
    ConnectionEnded,
}

fn poll(env: &mut JNIEnv<'_>, request: &mut Request) -> jni::errors::Result<Poll> {
    if let Some(expected) = &request.connection {
        let current = connection(env)?;
        if !env.is_same_object(&current, expected.as_obj())? {
            return Ok(Poll::ConnectionEnded);
        }
        if request.awaiting_player {
            return Ok(Poll::Waiting);
        }
    }
    let window = bridge::loaded_system_class(env, "zombie.GameWindow")?;
    if window.is_null() {
        return Ok(Poll::Waiting);
    }
    let states = env
        .get_static_field(window, "states", "Lzombie/gameStates/GameStateMachine;")?
        .l()?;
    let current = if states.is_null() {
        JObject::null()
    } else {
        env.get_field(states, "current", "Lzombie/gameStates/GameState;")?
            .l()?
    };
    let newly_observed = if let Some(loading) = &request.loading {
        if !env.is_same_object(&current, loading.as_obj())? {
            return Ok(Poll::LoadingEnded);
        }
        None
    } else {
        if current.is_null() {
            return Ok(Poll::Waiting);
        }
        let loading = bridge::loaded_system_class(env, "zombie.gameStates.GameLoadingState")?;
        if loading.is_null() || !env.is_instance_of(&current, loading)? {
            return Ok(Poll::Waiting);
        }
        Some(env.new_global_ref(&current)?)
    };
    if Instant::now() >= request.deadline {
        return Ok(Poll::Waiting);
    }
    // enter() may still clear this. The game's update consumes it only after its readiness checks.
    env.set_field(&current, "forceDone", "Z", JValue::Bool(1))?;
    if let Some(loading) = newly_observed {
        request.loading = Some(loading);
    }
    Ok(Poll::Waiting)
}

#[cfg(test)]
mod tests {
    use super::{Argument, Duration, Instant, Watch};

    #[test]
    fn timeout_defaults_to_five_minutes_and_clamps_finite_seconds() {
        for (argument, expected) in [
            (Argument::Default, Duration::from_secs(300)),
            (Argument::Seconds(-1.0), Duration::from_secs(10)),
            (Argument::Seconds(10.0), Duration::from_secs(10)),
            (Argument::Seconds(25.5), Duration::from_millis(25_500)),
            (Argument::Seconds(1800.0), Duration::from_secs(1800)),
            (Argument::Seconds(f64::MAX), Duration::from_secs(1800)),
        ] {
            assert_eq!(argument.timeout().unwrap(), Some(expected));
        }
        assert_eq!(Argument::Cancel.timeout().unwrap(), None);
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(Argument::Seconds(value).timeout().is_err());
        }
        assert!(Argument::Invalid.timeout().is_err());
    }

    #[test]
    fn pending_request_renews_expires_and_cancels() {
        let mut watch = Watch {
            pending: None,
            running: false,
        };
        let now = Instant::now();
        assert!(watch.cancel().is_none());
        watch.arm(now, Duration::from_secs(10));
        assert!(watch.expire(now + Duration::from_secs(9)).is_none());
        watch.arm(now + Duration::from_secs(9), Duration::from_secs(20));
        assert!(watch.expire(now + Duration::from_secs(10)).is_none());
        assert!(watch.expire(now + Duration::from_secs(29)).is_some());
        assert!(watch.expire(now + Duration::from_secs(30)).is_none());
        watch.arm(now + Duration::from_secs(30), Duration::from_secs(10));
        assert!(watch.cancel().is_some());
        assert!(watch.cancel().is_none());
        assert!(watch.expire(now + Duration::from_secs(40)).is_none());
    }
}
