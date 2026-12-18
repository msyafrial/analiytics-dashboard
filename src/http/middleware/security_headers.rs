use laravel::http::{Middleware, Next, Request, Response, header::HeaderName, header::HeaderValue};
use laravel::view;

pub struct SecurityHeadersMiddleware {
    pub csp_enabled: bool,
    pub hsts_enabled: bool,
    pub hsts_max_age: u64,
}

impl Middleware for SecurityHeadersMiddleware {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let nonce = laravel::str::random(24);
        if self.csp_enabled {
            view::use_csp_nonce(&nonce);
        }

        let mut response = next.run(request).await;

        let headers = response.headers_mut();
        insert_static(headers, "x-content-type-options", "nosniff");
        insert_static(headers, "x-frame-options", "DENY");
        insert_static(
            headers,
            "referrer-policy",
            "strict-origin-when-cross-origin",
        );
        insert_static(
            headers,
            "permissions-policy",
            "camera=(), microphone=(), geolocation=()",
        );

        if self.csp_enabled {
            let csp = format!(
                "default-src 'self'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self' ws: wss:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
            );
            if let Ok(val) = HeaderValue::from_str(&csp) {
                headers.insert(HeaderName::from_static("content-security-policy"), val);
            }
        }

        if self.hsts_enabled && self.hsts_max_age > 0 {
            let hsts = format!("max-age={}; includeSubDomains", self.hsts_max_age);
            if let Ok(val) = HeaderValue::from_str(&hsts) {
                headers.insert(HeaderName::from_static("strict-transport-security"), val);
            }
        }

        Ok(response)
    }
}

fn insert_static(headers: &mut laravel::http::HeaderMap, name: &'static str, value: &'static str) {
    headers.insert(
        HeaderName::from_static(name),
        HeaderValue::from_static(value),
    );
}
