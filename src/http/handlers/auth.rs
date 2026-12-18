use crate::http::handlers::{dashboard, record_audit};
use crate::models::User;
use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::http::{HeaderMap, HeaderValue, IntoResponse, Redirect, Request, Response, header};
use laravel::rate_limit::{self, Limit};
use laravel::validation::ValidRequest;
use laravel::view::{View, view};
use serde_json::json;

#[laravel::input]
#[validate(anyone)]
pub struct LoginForm {
    #[transform(lowercase)]
    #[validate(required, email)]
    pub email: String,
    #[validate(required)]
    pub password: Password,
    #[serde(default)]
    pub remember: bool,
}

#[laravel::auth::page(login)]
pub async fn login_page() -> View {
    view("auth.login", ())
}

pub async fn login(auth: Auth<User>, form: ValidRequest<LoginForm>) -> laravel::Result<Response> {
    let limit = Limit::per_minute(10);
    let key = format!("login:{}|{}", form.email, form.request().ip());
    rate_limit::check(&key, limit).await??;

    match auth
        .attempt(&form.email, &form.password)
        .remember(form.remember)
        .await
    {
        Ok(user) => {
            rate_limit::clear(&key).await?;
            record_audit(
                Some(&user),
                "auth.login",
                "user",
                &user.id.to_string(),
                json!({ "email": user.email }),
                Some(form.request().headers()),
            )
            .await;

            // Keep post-login redirects relative so reverse-proxy TLS termination
            // never downgrades Location to http:// and trips CSP `form-action 'self'`.
            let mut response = Redirect::intended(dashboard::index, ()).into_response();
            if let Some(rel) = response
                .headers_mut()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(to_relative_path)
                && let Ok(val) = HeaderValue::from_str(&rel)
            {
                response.headers_mut().insert(header::LOCATION, val);
            }
            Ok(response)
        }
        Err(err) => {
            rate_limit::hit(&key, limit).await?;
            record_audit(
                None,
                "auth.failed",
                "user",
                &form.email,
                json!({ "email": form.email }),
                Some(form.request().headers()),
            )
            .await;
            Err(err)
        }
    }
}

fn to_relative_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let candidate = if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        match rest.find(['/', '?', '#']) {
            Some(idx) => &rest[idx..],
            None => "/",
        }
    } else {
        trimmed
    };

    let normalized = if candidate.starts_with('/') {
        candidate.to_owned()
    } else if candidate.starts_with('?') || candidate.starts_with('#') {
        format!("/{candidate}")
    } else {
        return "/".to_owned();
    };

    if normalized.starts_with("//") || normalized.starts_with("/\\") {
        "/".to_owned()
    } else {
        normalized
    }
}

pub async fn logout(
    auth: Auth<User>,
    headers: HeaderMap,
    _request: Request,
) -> laravel::Result<Redirect> {
    let current = auth.user().await?;
    auth.logout().await?;
    if let Some(u) = current.as_ref() {
        record_audit(
            Some(u),
            "auth.logout",
            "user",
            &u.id.to_string(),
            json!({ "email": u.email }),
            Some(&headers),
        )
        .await;
    }
    Ok(Redirect::to("/login"))
}

#[cfg(test)]
mod tests {
    use super::to_relative_path;

    #[test]
    fn normalizes_absolute_and_scheme_relative_redirects_to_local_paths() {
        assert_eq!(to_relative_path("http://analytics.iotaru.my.id/"), "/");
        assert_eq!(to_relative_path("http://analytics.iotaru.my.id"), "/");
        assert_eq!(
            to_relative_path("https://analytics.iotaru.my.id/reader?window=60"),
            "/reader?window=60"
        );
        assert_eq!(
            to_relative_path("http://analytics.iotaru.my.id?tab=1"),
            "/?tab=1"
        );
        assert_eq!(to_relative_path("/brokers"), "/brokers");
        assert_eq!(to_relative_path("//evil.attacker/login"), "/");
        assert_eq!(to_relative_path("/\\evil.attacker"), "/");
        assert_eq!(to_relative_path("javascript:alert(1)"), "/");
    }
}
