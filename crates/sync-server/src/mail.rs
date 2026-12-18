//! Sending password reset codes (through Resend).

/// Sender when `MAIL_FROM` isn't set. The domain must be verified in Resend.
const DEFAULT_FROM: &str = "Nitebox <no-reply@nitebox.app>";

pub struct Mailer {
    resend: Option<(String, String)>,
    http: reqwest::Client,
}

impl Mailer {
    pub fn from_env() -> Self {
        let key = std::env::var("RESEND_API_KEY")
            .ok()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        let from = std::env::var("MAIL_FROM")
            .ok()
            .map(|f| f.trim().to_owned())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| DEFAULT_FROM.into());
        match &key {
            Some(_) => tracing::info!(from, "password reset emails go out through Resend"),
            None => tracing::warn!(
                "RESEND_API_KEY not set: password reset codes go to the log (testing only)"
            ),
        }
        Self {
            resend: key.map(|k| (k, from)),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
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
                "Your Nitebox password reset code is {code}\n\n\
                 Type it in Nitebox (Settings > Accounts) to choose a new password. \
                 It expires in 10 minutes.\n\n\
                 If you didn't ask for this, ignore this email; your password stays the same.\n\n\
                 Nitebox · https://nitebox.app"
            ),
            "html": html(code),
        });
        let res = self
            .http
            .post("https://api.resend.com/emails")
            .bearer_auth(key)
            .json(&body)
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            let detail = res.text().await.unwrap_or_default();
            anyhow::bail!(
                "Resend returned {status}: {}",
                detail.chars().take(300).collect::<String>()
            );
        }
        Ok(())
    }
}

/// The email's HTML part: the code big and easy to read. `code` is six
/// digits made here, so it needs no escaping.
fn html(code: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html><body style="margin:0;padding:0;background:#141416;">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="background:#141416;padding:32px 16px;">
<tr><td align="center">
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:460px;background:#1e1e22;border-radius:16px;padding:32px;font-family:Segoe UI,Helvetica,Arial,sans-serif;color:#f1ece2;">
<tr><td style="font-size:20px;font-weight:700;letter-spacing:4px;padding-bottom:24px;">NITEBOX</td></tr>
<tr><td style="font-size:16px;line-height:24px;padding-bottom:20px;">Here is your password reset code. Type it in Nitebox (Settings &gt; Accounts) to choose a new password.</td></tr>
<tr><td align="center" style="padding:8px 0 24px;"><span style="display:inline-block;font-size:34px;font-weight:700;letter-spacing:10px;background:#2a2a30;border-radius:12px;padding:14px 22px;color:#ffffff;">{code}</span></td></tr>
<tr><td style="font-size:14px;line-height:21px;color:#a9a39a;">It expires in 10 minutes. If you didn't ask for this, ignore this email; your password stays the same.</td></tr>
</table>
<p style="font-family:Segoe UI,Helvetica,Arial,sans-serif;font-size:12px;color:#6f6a63;padding-top:16px;">Nitebox · <a href="https://nitebox.app" style="color:#6f6a63;">nitebox.app</a></p>
</td></tr></table>
</body></html>"#
    )
}
