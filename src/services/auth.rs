use std::sync::Arc;

use serde::Serialize;
use servarr_auth::{
    DEFAULT_SESSION_DAYS, constant_time_eq, generate_token, hash_password, hash_token, now_rfc3339,
    session_timestamps, validate_password, validate_username, verify_password,
};
use time::OffsetDateTime;
use tokio::sync::OnceCell;

use super::ServiceError;
use crate::repositories::auth::{AuthRepository, NewUser, UserRecord};

pub const SESSION_COOKIE: &str = "prowlarr_session";
const API_KEY_SETTING: &str = "auth.api_key";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub id: i64,
    pub identifier: String,
    pub username: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub setup_required: bool,
    pub authenticated: bool,
}

pub struct AuthService {
    repository: Arc<dyn AuthRepository>,
    api_key: OnceCell<String>,
    secure_cookies: bool,
    setup_lock: tokio::sync::Mutex<()>,
}

impl AuthService {
    pub fn new(
        repository: Arc<dyn AuthRepository>,
        configured_api_key: Option<String>,
        secure_cookies: bool,
    ) -> Self {
        let api_key = OnceCell::new();

        if let Some(value) = api_key_value(configured_api_key) {
            let _ = api_key.set(value);
        }

        Self {
            repository,
            api_key,
            secure_cookies,
            setup_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn secure_cookies(&self) -> bool {
        self.secure_cookies
    }

    pub async fn status(&self, token: Option<&str>) -> Result<AuthStatus, ServiceError> {
        let setup_required = self.repository.count_users().await? == 0;
        let authenticated = match token {
            Some(token) => self.authenticate(token).await?.is_some(),
            None => false,
        };

        Ok(AuthStatus {
            setup_required,
            authenticated,
        })
    }

    pub async fn setup(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(AuthUser, String), ServiceError> {
        let _guard = self.setup_lock.lock().await;

        if self.repository.count_users().await? > 0 {
            return Err(ServiceError::Conflict(
                "initial setup has already been completed".to_string(),
            ));
        }

        let username = validate_username(username)
            .map_err(|error| ServiceError::BadRequest(error.to_string()))?;
        validate_password(password).map_err(|error| ServiceError::BadRequest(error.to_string()))?;

        let user = self.create_user(&username, password).await?;
        let token = self.create_session(user.id).await?;

        Ok((user, token))
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(AuthUser, String), ServiceError> {
        let user = self
            .repository
            .find_user_by_username(username.trim())
            .await?
            .ok_or_else(|| {
                ServiceError::Unauthorized("invalid username or password".to_string())
            })?;

        if !verify_password(&user.password_hash, password) {
            return Err(ServiceError::Unauthorized(
                "invalid username or password".to_string(),
            ));
        }

        let auth_user = AuthUser::from(user.clone());
        let token = self.create_session(user.id).await?;

        Ok((auth_user, token))
    }

    pub async fn authenticate(&self, token: &str) -> Result<Option<AuthUser>, ServiceError> {
        if token.is_empty() {
            return Ok(None);
        }

        let now = now_rfc3339();
        let user = self
            .repository
            .find_user_by_session(&hash_token(token), &now)
            .await?;

        Ok(user.map(AuthUser::from))
    }

    pub async fn logout(&self, token: &str) -> Result<(), ServiceError> {
        if !token.is_empty() {
            self.repository.delete_session(&hash_token(token)).await?;
        }

        Ok(())
    }

    pub async fn api_key(&self) -> Result<String, ServiceError> {
        let key = self
            .api_key
            .get_or_try_init(|| async {
                if let Some(value) = self.repository.get_setting(API_KEY_SETTING).await? {
                    return Ok::<String, ServiceError>(value);
                }

                let key = generate_token();
                self.repository.set_setting(API_KEY_SETTING, &key).await?;
                tracing::warn!(
                    api_key = %key,
                    "generated API key; use the X-Api-Key header for automation"
                );

                Ok(key)
            })
            .await?;

        Ok(key.clone())
    }

    pub async fn authenticate_api_key(&self, provided: &str) -> Result<bool, ServiceError> {
        let expected = self.api_key().await?;

        Ok(!provided.is_empty() && constant_time_eq(provided.as_bytes(), expected.as_bytes()))
    }

    async fn create_user(&self, username: &str, password: &str) -> Result<AuthUser, ServiceError> {
        let now = now_rfc3339();
        let user = self
            .repository
            .insert_user(NewUser {
                identifier: uuid::Uuid::new_v4().to_string(),
                username: username.to_string(),
                password_hash: hash_password(password)
                    .map_err(|error| ServiceError::Internal(anyhow::anyhow!(error.to_string())))?,
                created_at: now.clone(),
                updated_at: now,
            })
            .await?;

        Ok(user.into())
    }

    async fn create_session(&self, user_id: i64) -> Result<String, ServiceError> {
        let token = generate_token();
        let timestamps = session_timestamps(OffsetDateTime::now_utc(), DEFAULT_SESSION_DAYS);

        self.repository
            .delete_expired_sessions(&timestamps.now)
            .await?;
        self.repository
            .create_session(
                &hash_token(&token),
                user_id,
                &timestamps.expires_at,
                &timestamps.now,
            )
            .await?;

        Ok(token)
    }
}

impl From<UserRecord> for AuthUser {
    fn from(user: UserRecord) -> Self {
        Self {
            id: user.id,
            identifier: user.identifier,
            username: user.username,
        }
    }
}

fn api_key_value(api_key: Option<String>) -> Option<String> {
    api_key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("PROWLARR_RS_API_KEY")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_password_hashes_created_by_argon2_0_5() {
        let hash = "$argon2id$v=19$m=19456,t=2,p=1$7ZjiRXNVm93Ku/dV+2cKBw$NOlQKKROTVvU0TluKMJGjVulFb0ISMhef55NJdM3vDA";
        assert!(verify_password(hash, "correct horse"));
        assert!(!verify_password(hash, "wrong password"));
        assert!(!verify_password("not a phc string", "correct horse"));
    }
}
