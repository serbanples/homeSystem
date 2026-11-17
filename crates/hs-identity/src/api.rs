//! HTTP handlers. Paths are relative to `/api/v1`.

use axum::{extract::State, http::StatusCode};
use hs_api_types::v1::{
    ApiError, ChangePasswordRequest, CreateUserRequest, LoginRequest, Page, PageQuery,
    RefreshRequest, Session, SignInMethod, TokenResponse, UpdateUserRequest, User,
};
use hs_core::{
    auth::{AuthUser, Claims},
    http::{ApiJson, ApiPath, ApiQuery},
    AppError, AppResult,
};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    passwords,
    store::{self, NewUser},
    tokens, AppState,
};

const AUTH: &str = "auth";
const USERS: &str = "users";
const INVALID_LOGIN: &str = "invalid username or password";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(login))
        .routes(routes!(refresh))
        .routes(routes!(logout))
        .routes(routes!(me))
        .routes(routes!(change_password))
        .routes(routes!(list_sessions))
        .routes(routes!(revoke_session))
        .routes(routes!(list_users, create_user))
        .routes(routes!(get_user, update_user, delete_user))
        .merge(crate::pairing::routes())
}

// --- auth -------------------------------------------------------------------

/// Log in with username and password.
#[utoipa::path(post, path = "/auth/login", tag = AUTH,
    request_body = LoginRequest,
    responses(
        (status = 200, body = TokenResponse),
        (status = 401, description = "Wrong username or password", body = ApiError),
        (status = 403, description = "Account disabled", body = ApiError),
    ))]
async fn login(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<LoginRequest>,
) -> AppResult<ApiJson<TokenResponse>> {
    // Invalid usernames can't exist; still run a hash so timing doesn't leak that.
    let username = passwords::normalize_username(&req.username).ok();
    let found = match &username {
        Some(u) => store::get_user_for_login(&state.db, u).await?,
        None => None,
    };
    let (user, hash) = match found {
        Some((user, hash)) => (Some(user), Some(hash)),
        None => (None, None),
    };
    let password_ok = passwords::verify(req.password, hash).await?;
    let user = match user {
        Some(user) if password_ok => user,
        _ => return Err(AppError::unauthorized(INVALID_LOGIN)),
    };
    if user.disabled {
        return Err(AppError::forbidden("account disabled"));
    }

    let device = device_label(req.device_name);
    let secret = tokens::new_secret();
    let session = store::create_session(
        &state.db,
        user.id,
        &device,
        SignInMethod::Password,
        &secret.hash,
        store::now() + state.refresh_ttl_secs(),
    )
    .await?;
    tracing::info!(user = %user.id, %session, "login");
    state
        .token_response(user, session, &secret.secret)
        .map(ApiJson)
}

/// Exchange a refresh token for a new token pair. The old refresh token stops
/// working; presenting it again revokes the session.
#[utoipa::path(post, path = "/auth/refresh", tag = AUTH,
    request_body = RefreshRequest,
    responses(
        (status = 200, body = TokenResponse),
        (status = 401, description = "Invalid, expired, reused or revoked refresh token", body = ApiError),
    ))]
async fn refresh(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<RefreshRequest>,
) -> AppResult<ApiJson<TokenResponse>> {
    let invalid = || AppError::unauthorized("invalid refresh token");
    let (session_id, secret) = tokens::parse(&req.refresh_token).ok_or_else(invalid)?;
    let session = store::get_session(&state.db, session_id)
        .await?
        .ok_or_else(invalid)?;
    if session.revoked || session.expires_at <= store::now() {
        return Err(invalid());
    }
    let presented = tokens::hash_secret(secret);
    if !tokens::hashes_match(&presented, &session.refresh_hash) {
        // A previously rotated token was replayed: assume it was stolen.
        tracing::warn!(session = %session.id, "refresh token reuse detected; revoking session");
        store::revoke_session(&state.db, session.id).await?;
        return Err(invalid());
    }
    let user = store::get_user(&state.db, session.user_id)
        .await?
        .ok_or_else(invalid)?;
    if user.disabled {
        store::revoke_session(&state.db, session.id).await?;
        return Err(invalid());
    }

    let next = tokens::new_secret();
    let rotated = store::rotate_refresh(
        &state.db,
        session.id,
        &presented,
        &next.hash,
        store::now() + state.refresh_ttl_secs(),
    )
    .await?;
    if !rotated {
        // Lost a race with a concurrent refresh of the same token: treat as reuse.
        store::revoke_session(&state.db, session.id).await?;
        return Err(invalid());
    }
    state
        .token_response(user, session.id, &next.secret)
        .map(ApiJson)
}

/// Log out this device (revokes its session; the access token expires on its own).
#[utoipa::path(post, path = "/auth/logout", tag = AUTH,
    security(("bearer" = [])),
    responses((status = 204), (status = 401, body = ApiError)))]
async fn logout(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> AppResult<StatusCode> {
    store::revoke_session(&state.db, claims.sid).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- me ---------------------------------------------------------------------

/// The logged-in user.
#[utoipa::path(get, path = "/me", tag = USERS,
    security(("bearer" = [])),
    responses((status = 200, body = User), (status = 401, body = ApiError)))]
async fn me(State(state): State<AppState>, AuthUser(claims): AuthUser) -> AppResult<ApiJson<User>> {
    load_user(&state, claims.sub).await.map(ApiJson)
}

/// Change your own password. Logs out your other devices.
#[utoipa::path(put, path = "/me/password", tag = USERS,
    security(("bearer" = [])),
    request_body = ChangePasswordRequest,
    responses(
        (status = 204),
        (status = 400, description = "New password too weak", body = ApiError),
        (status = 403, description = "Current password wrong", body = ApiError),
    ))]
async fn change_password(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiJson(req): ApiJson<ChangePasswordRequest>,
) -> AppResult<StatusCode> {
    passwords::validate(&req.new_password)?;
    let current = store::get_password_hash(&state.db, claims.sub).await?;
    if !passwords::verify(req.current_password, current).await? {
        return Err(AppError::forbidden("current password is wrong"));
    }
    let hash = passwords::hash(req.new_password).await?;
    store::update_user(&state.db, claims.sub, None, None, None, Some(&hash)).await?;
    store::revoke_all_sessions(&state.db, claims.sub, Some(claims.sid)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Devices where you are logged in.
#[utoipa::path(get, path = "/me/sessions", tag = USERS,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<Session>), (status = 401, body = ApiError)))]
async fn list_sessions(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
) -> AppResult<ApiJson<Vec<Session>>> {
    Ok(ApiJson(
        store::list_sessions(&state.db, claims.sub, claims.sid).await?,
    ))
}

/// Log out one of your devices.
#[utoipa::path(delete, path = "/me/sessions/{id}", tag = USERS,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = ApiError)))]
async fn revoke_session(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<StatusCode> {
    if store::revoke_user_session(&state.db, claims.sub, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("no such session"))
    }
}

// --- users (admin) ----------------------------------------------------------

/// All users, by username. Admin only.
#[utoipa::path(get, path = "/users", tag = USERS,
    security(("bearer" = [])),
    params(PageQuery),
    responses((status = 200, body = Page<User>), (status = 403, body = ApiError)))]
async fn list_users(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiQuery(page): ApiQuery<PageQuery>,
) -> AppResult<ApiJson<Page<User>>> {
    claims.require_admin()?;
    let limit = page.effective_limit();
    let mut items = store::list_users(&state.db, page.cursor.as_deref(), limit + 1).await?;
    let next_cursor = if items.len() > limit as usize {
        items.truncate(limit as usize);
        items.last().map(|u| u.username.clone())
    } else {
        None
    };
    Ok(ApiJson(Page { items, next_cursor }))
}

/// Create a user. Admin only.
#[utoipa::path(post, path = "/users", tag = USERS,
    security(("bearer" = [])),
    request_body = CreateUserRequest,
    responses(
        (status = 201, body = User),
        (status = 400, body = ApiError),
        (status = 403, body = ApiError),
        (status = 409, description = "Username taken", body = ApiError),
    ))]
async fn create_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiJson(req): ApiJson<CreateUserRequest>,
) -> AppResult<(StatusCode, ApiJson<User>)> {
    claims.require_admin()?;
    let user = create_user_inner(&state, req).await?;
    Ok((StatusCode::CREATED, ApiJson(user)))
}

/// A user. Admins can read anyone; others only themselves.
#[utoipa::path(get, path = "/users/{id}", tag = USERS,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = User), (status = 404, body = ApiError)))]
async fn get_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<ApiJson<User>> {
    if id != claims.sub {
        // Don't reveal whether other users exist to non-admins.
        claims
            .require_admin()
            .map_err(|_| AppError::not_found("no such user"))?;
    }
    load_user(&state, id).await.map(ApiJson)
}

/// Change a user's name, role, disabled flag or password. Admin only.
/// Disabling or resetting the password logs the user out everywhere.
#[utoipa::path(patch, path = "/users/{id}", tag = USERS,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateUserRequest,
    responses(
        (status = 200, body = User),
        (status = 404, body = ApiError),
        (status = 409, description = "Would leave no active admin", body = ApiError),
    ))]
async fn update_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
    ApiJson(req): ApiJson<UpdateUserRequest>,
) -> AppResult<ApiJson<User>> {
    claims.require_admin()?;
    let user = load_user(&state, id).await?;

    let display_name = req
        .display_name
        .as_deref()
        .map(passwords::normalize_display_name)
        .transpose()?;
    let loses_admin = user.role.is_admin()
        && !user.disabled
        && (req.role.is_some_and(|r| !r.is_admin()) || req.disabled == Some(true));
    if loses_admin {
        ensure_other_admin(&state, id).await?;
    }
    let password_hash = match req.password {
        Some(pw) => {
            passwords::validate(&pw)?;
            Some(passwords::hash(pw).await?)
        }
        None => None,
    };

    let updated = store::update_user(
        &state.db,
        id,
        display_name.as_deref(),
        req.role,
        req.disabled,
        password_hash.as_deref(),
    )
    .await?
    .ok_or_else(|| AppError::not_found("no such user"))?;
    if req.disabled == Some(true) || password_hash.is_some() {
        store::revoke_all_sessions(&state.db, id, None).await?;
    }
    Ok(ApiJson(updated))
}

/// Delete a user and all their sessions. Admin only; you can't delete yourself.
#[utoipa::path(delete, path = "/users/{id}", tag = USERS,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 204),
        (status = 404, body = ApiError),
        (status = 409, description = "Deleting yourself or the last admin", body = ApiError),
    ))]
async fn delete_user(
    State(state): State<AppState>,
    AuthUser(claims): AuthUser,
    ApiPath(id): ApiPath<Uuid>,
) -> AppResult<StatusCode> {
    claims.require_admin()?;
    if id == claims.sub {
        return Err(AppError::conflict("you can't delete your own account"));
    }
    let user = load_user(&state, id).await?;
    if user.role.is_admin() && !user.disabled {
        ensure_other_admin(&state, id).await?;
    }
    store::delete_user(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- helpers ----------------------------------------------------------------

/// A device name for the session list: trimmed, at most 64 characters, no
/// control characters.
pub(crate) fn device_label(name: Option<String>) -> String {
    name.map(|d| {
        d.trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect::<String>()
    })
    .filter(|d| !d.is_empty())
    .unwrap_or_else(|| "Unknown device".to_owned())
}

async fn load_user(state: &AppState, id: Uuid) -> AppResult<User> {
    store::get_user(&state.db, id)
        .await?
        .ok_or_else(|| AppError::not_found("no such user"))
}

async fn ensure_other_admin(state: &AppState, id: Uuid) -> AppResult<()> {
    if store::count_other_active_admins(&state.db, id).await? == 0 {
        Err(AppError::conflict(
            "this is the last active admin; promote someone else first",
        ))
    } else {
        Ok(())
    }
}

/// Validate and create a user (shared by the API and the CLI).
pub async fn create_user_inner(state: &AppState, req: CreateUserRequest) -> AppResult<User> {
    let username = passwords::normalize_username(&req.username)?;
    let display_name =
        passwords::normalize_display_name(req.display_name.as_deref().unwrap_or(&username))?;
    passwords::validate(&req.password)?;
    let hash = passwords::hash(req.password).await?;
    store::create_user(
        &state.db,
        NewUser {
            username: &username,
            display_name: &display_name,
            password_hash: &hash,
            role: req.role,
        },
    )
    .await?
    .ok_or_else(|| {
        AppError::conflict("username already taken").with_field("username", "already taken")
    })
}

impl AppState {
    pub(crate) fn refresh_ttl_secs(&self) -> i64 {
        i64::try_from(self.refresh_ttl.as_secs()).unwrap_or(i64::MAX / 2)
    }

    pub(crate) fn token_response(
        &self,
        user: User,
        session: Uuid,
        secret: &str,
    ) -> AppResult<TokenResponse> {
        let claims = Claims::new(user.id, session, user.role, self.access_ttl);
        Ok(TokenResponse {
            access_token: self.issuer.sign(&claims)?,
            token_type: "Bearer".to_owned(),
            expires_in: self.access_ttl.as_secs(),
            refresh_token: tokens::format(session, secret),
            user,
        })
    }
}
