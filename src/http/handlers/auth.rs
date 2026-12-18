use crate::http::handlers::{dashboard, record_audit};
use crate::models::User;
use laravel::auth::Auth;
use laravel::hash::Password;
use laravel::http::{HeaderMap, Redirect, Request};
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

pub async fn login(auth: Auth<User>, form: ValidRequest<LoginForm>) -> laravel::Result<Redirect> {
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
            Ok(Redirect::intended(dashboard::index, ()))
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
