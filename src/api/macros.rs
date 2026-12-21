//! Runtime forwarding macros used at the top of every server function.
//!
//! The macro only expands inside a `#[server]` body in a native all-in-one
//! build. Web clients never compile the server body, and pure server builds
//! always resolve `BackendMode::Local`.
//!
//! Progress-capable controllers pass an identifier as the first argument so
//! the local activity guard is visible to the controller body; controllers
//! without progress reporting use the existing shorter form.

#[allow(unused_macros)]
macro_rules! remote_forward_no_body {
    (
        $guard:ident,
        $method:ident,
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?]
    ) => {
        #[cfg(feature = "remote-backend")]
        {
            if $crate::backend::is_remote() {
                return $crate::api::remote::call(
                    ::dioxus::fullstack::Method::$method,
                    &format!($path $(, $path_arg)*),
                    Some(::serde_json::json!({
                        $(stringify!($query_arg): $query_arg),*
                    })),
                    None,
                )
                .await;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let $guard = $crate::request_activity::begin_local(
            stringify!($method),
            &format!($path $(, $path_arg)*),
        );
    };
}

#[allow(unused_macros)]
macro_rules! remote_forward_body {
    (
        $guard:ident,
        $method:ident,
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?]
    ) => {
        #[cfg(feature = "remote-backend")]
        {
            if $crate::backend::is_remote() {
                return $crate::api::remote::call(
                    ::dioxus::fullstack::Method::$method,
                    &format!($path $(, $path_arg)*),
                    Some(::serde_json::json!({
                        $(stringify!($query_arg): $query_arg),*
                    })),
                    Some(::serde_json::json!({
                        $(stringify!($body_arg): $body_arg),*
                    })),
                )
                .await;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let $guard = $crate::request_activity::begin_local(
            stringify!($method),
            &format!($path $(, $path_arg)*),
        );
    };
}

#[allow(unused_macros)]
macro_rules! remote_get {
    ($guard:ident, $path:literal, [$($path_arg:ident),* $(,)?], [$($query_arg:ident),* $(,)?]) => {
        remote_forward_no_body!($guard, GET, $path, [$($path_arg),*], [$($query_arg),*]);
    };
    ($path:literal, [$($path_arg:ident),* $(,)?], [$($query_arg:ident),* $(,)?]) => {
        remote_forward_no_body!(__api_activity, GET, $path, [$($path_arg),*], [$($query_arg),*]);
    };
}

#[allow(unused_macros)]
macro_rules! remote_delete {
    ($guard:ident, $path:literal, [$($path_arg:ident),* $(,)?], [$($query_arg:ident),* $(,)?]) => {
        remote_forward_no_body!($guard, DELETE, $path, [$($path_arg),*], [$($query_arg),*]);
    };
    ($path:literal, [$($path_arg:ident),* $(,)?], [$($query_arg:ident),* $(,)?]) => {
        remote_forward_no_body!(__api_activity, DELETE, $path, [$($path_arg),*], [$($query_arg),*]);
    };
}

#[allow(unused_macros)]
macro_rules! remote_post {
    (
        $guard:ident,
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?]
    ) => {
        remote_forward_body!($guard, POST, $path, [$($path_arg),*], [$($query_arg),*], [$($body_arg),*]);
    };
    (
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?]
    ) => {
        remote_forward_body!(__api_activity, POST, $path, [$($path_arg),*], [$($query_arg),*], [$($body_arg),*]);
    };
}

#[allow(unused_macros)]
macro_rules! remote_post_with_timeout {
    (
        $guard:ident,
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?],
        $timeout:expr
    ) => {
        #[cfg(feature = "remote-backend")]
        {
            if $crate::backend::is_remote() {
                return $crate::api::remote::call_with_timeout(
                    ::dioxus::fullstack::Method::POST,
                    &format!($path $(, $path_arg)*),
                    Some(::serde_json::json!({
                        $(stringify!($query_arg): $query_arg),*
                    })),
                    Some(::serde_json::json!({
                        $(stringify!($body_arg): $body_arg),*
                    })),
                    $timeout,
                )
                .await;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let $guard = $crate::request_activity::begin_local(
            "POST",
            &format!($path $(, $path_arg)*),
        );
    };
    (
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?],
        $timeout:expr
    ) => {
        remote_post_with_timeout!(
            __api_activity,
            $path,
            [$($path_arg),*],
            [$($query_arg),*],
            [$($body_arg),*],
            $timeout
        );
    };
}

/// Forward an encryption call that returns an `UnlockResult` and remember the
/// session token issued by the remote server.
#[allow(unused_macros)]
macro_rules! remote_post_session {
    ($guard:ident, $path:literal, $body:tt) => {
        #[cfg(feature = "remote-backend")]
        {
            if $crate::backend::is_remote() {
                let result: $crate::domain::encryption::UnlockResult = $crate::api::remote::call(
                    ::dioxus::fullstack::Method::POST,
                    $path,
                    Some(::serde_json::json!({})),
                    Some(::serde_json::json!($body)),
                )
                .await?;
                if let Some(token) = result.session_token.as_deref() {
                    $crate::backend::set_session_token(token);
                }
                return Ok(result);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let $guard = $crate::request_activity::begin_local("POST", $path);
    };
    ($path:literal, $body:tt) => {
        remote_post_session!(__api_activity, $path, $body);
    };
}

#[allow(unused_macros)]
macro_rules! remote_put {
    (
        $guard:ident,
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?]
    ) => {
        remote_forward_body!($guard, PUT, $path, [$($path_arg),*], [$($query_arg),*], [$($body_arg),*]);
    };
    (
        $path:literal,
        [$($path_arg:ident),* $(,)?],
        [$($query_arg:ident),* $(,)?],
        [$($body_arg:ident),* $(,)?]
    ) => {
        remote_forward_body!(__api_activity, PUT, $path, [$($path_arg),*], [$($query_arg),*], [$($body_arg),*]);
    };
}
