use laravel::http::{IntoResponse, Middleware, Next, Redirect, Request, Response};

pub struct HttpsRedirectMiddleware {
    pub enabled: bool,
    pub target_origin: String,
}

impl Middleware for HttpsRedirectMiddleware {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if !self.enabled {
            return Ok(next.run(request).await);
        }

        let forwarded_proto = request
            .headers()
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");

        if forwarded_proto.eq_ignore_ascii_case("http") {
            let path_and_query = request
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/");
            let target = format!(
                "{}{}",
                self.target_origin.trim_end_matches('/'),
                path_and_query
            );
            return Ok(Redirect::to(target).permanent().into_response());
        }

        Ok(next.run(request).await)
    }
}
