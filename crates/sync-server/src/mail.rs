//! Sending password reset codes.

pub struct Mailer {
    resend: Option<(String, String)>,
    http: reqwest::Client,
}

impl Mailer {
    pub fn from_env() -> Self {
        let key = std::env::var("RESEND_API_KEY")
            .ok()
            .filter(|k| !k.is_empty());
        let from = std::env::var("MAIL_FROM")
            .ok()
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| "Nitebox <onboarding@resend.dev>".into());
        if key.is_none() {
            tracing::warn!(
                "RESEND_API_KEY not set: password reset codes go to the log (testing only)"
            );
        }
        Self {
            resend: key.map(|k| (k, from)),
            http: reqwest::Client::new(),
        }
    }

    pub async fn send_code(&self, to: &str, code: &str) -> anyhow::Result<()> {
        let Some((key, from)) = &self.resend else {
            tracing::info!(
                email = to,
                code,
                "password reset code (no mail provider configured)"
            );
            return Ok(());
        };
        let body = serde_json::json!({
            "from": from,
            "to": [to],
            "subject": format!("Your Nitebox password reset code: {code}"),
            "text": format!(
                "Your Nitebox password reset code is {code}\n\nIt expires in 10 minutes. If you didn't ask for it, you can ignore this email; your password stays the same."
            ),
        });
        let res = self
            .http
            .post("https://api.resend.com/emails")
            .bearer_auth(key)
            .json(&body)
            .send()
            .await?;
        if !res.status().is_success() {
            anyhow::bail!("Resend returned {}", res.status());
        }
        Ok(())
    }
}
