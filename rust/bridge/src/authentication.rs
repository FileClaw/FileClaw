//! Authentication prompts and credential replies.
use super::*;
impl ffi::ConnectionBrowser {
    pub(super) fn show_prompt(mut self: Pin<&mut Self>, prompt: Prompt) {
        match prompt {
            Prompt::HostKey {
                address,
                algorithm,
                fingerprint,
                saved_fingerprint,
                proxy,
                answer,
            } => {
                self.as_mut().mark_asked();
                self.as_mut().rust_mut().host_answer = Some(answer);
                self.as_mut().report(match (proxy, saved_fingerprint.is_some()) {
                    (false, true) => "Host key changed · Authentication blocked pending verification",
                    (false, false) => "Waiting for host verification",
                    (true, true) => "SSH proxy host key changed · Authentication blocked pending verification",
                    (true, false) => "Waiting for SSH proxy host verification",
                });
                self.as_mut().set_host_prompt_proxy(proxy);
                self.as_mut().set_saved_host_fingerprint(QString::from(
                    saved_fingerprint.unwrap_or_default(),
                ));
                self.set_host_prompt(QString::from(format!(
                    "{address}\n{algorithm}\n{fingerprint}"
                )));
            }
            Prompt::Secret {
                is_passphrase: _,
                key_name,
                verified_fingerprint,
                retry,
                answer,
            } => {
                let ticket = uuid::Uuid::new_v4().to_string();
                let wallet = self.rust().last_connection.as_ref().and_then(|options| {
                    let id = QString::from(options.wallet_id?.to_string());
                    let fingerprint = verified_fingerprint.as_ref()?;
                    if !self.wallet_reference_active(&id) {
                        return None;
                    }
                    let scope = serde_json::to_string(&(&options.endpoint, fingerprint)).ok()?;
                    Some((id, QString::from(scope)))
                });
                // A saved password is supplied without asking the user.
                if wallet.is_none() || retry {
                    self.as_mut().mark_asked();
                }
                let (wallet_id, wallet_scope) = wallet.unwrap_or_default();
                self.as_mut().set_wallet_id(wallet_id);
                self.as_mut().set_wallet_scope(wallet_scope);
                self.as_mut().set_wallet_retry(retry);
                self.as_mut().set_secret_ticket(QString::from(ticket));
                self.as_mut().rust_mut().secret_answer = Some(answer);
                self.as_mut().report("Waiting for credentials");
                // What the dialog shows: the server, and the key file for a passphrase.
                let mut details = QMap::<QMapPair_QString_QVariant>::default();
                if let Some(options) = self.rust().last_connection.as_ref() {
                    let endpoint = &options.endpoint;
                    for (key, value) in [
                        ("host", endpoint.host().to_owned()),
                        ("user", endpoint.user().to_owned()),
                        (
                            "siteId",
                            options
                                .profile_id
                                .map(|id| id.to_string())
                                .unwrap_or_default(),
                        ),
                    ] {
                        details.insert(QString::from(key), QVariant::from(&QString::from(value)));
                    }
                    details.insert(
                        QString::from("port"),
                        QVariant::from(&i32::from(endpoint.port())),
                    );
                }
                let rejected = std::mem::take(&mut self.as_mut().rust_mut().remembered_rejected);
                details.insert(
                    QString::from("rememberedRejected"),
                    QVariant::from(&rejected),
                );
                // Only server passwords outside the password storage can be remembered.
                let rememberable = key_name.is_none()
                    && verified_fingerprint.is_some()
                    && self
                        .rust()
                        .last_connection
                        .as_ref()
                        .is_some_and(|options| options.wallet_id.is_none());
                details.insert(QString::from("canRemember"), QVariant::from(&rememberable));
                self.as_mut().rust_mut().secret_fingerprint = if rememberable {
                    verified_fingerprint.clone()
                } else {
                    None
                };
                details.insert(
                    QString::from("keyName"),
                    QVariant::from(&QString::from(key_name.clone().unwrap_or_default())),
                );
                self.as_mut().set_secret_details(QVariant::from(&details));
                self.set_secret_prompt(QString::from(match key_name {
                    Some(name) => format!("Passphrase for {name}"),
                    None => "SFTP password".to_owned(),
                }));
            }
            Prompt::Authenticating => self.report("Authenticating"),
        }
    }

    pub(super) fn accept_host(self: Pin<&mut Self>, trust: bool, save: bool) {
        let decision = match (trust, save) {
            (false, _) => TrustDecision::Reject,
            (true, false) => TrustDecision::Once,
            (true, true) => TrustDecision::Save,
        };
        self.answer_host(decision);
    }

    pub(super) fn replace_host(self: Pin<&mut Self>) {
        self.answer_host(TrustDecision::Replace);
    }

    pub(super) fn answer_host(mut self: Pin<&mut Self>, decision: TrustDecision) {
        let answer = self.as_mut().rust_mut().host_answer.take();
        self.as_mut().set_host_prompt(QString::default());
        self.set_saved_host_fingerprint(QString::default());
        if let Some(answer) = answer {
            let _ = answer.send(decision);
        }
    }

    pub(super) fn submit_secret(mut self: Pin<&mut Self>, secret: &QString, remember: bool) {
        let fingerprint = self.as_mut().rust_mut().secret_fingerprint.take();
        let pending = match (remember, fingerprint, self.rust().last_connection.as_ref()) {
            (true, Some(fingerprint), Some(options)) => Some((
                self.rust().request,
                remembered::key(&options.endpoint, &fingerprint),
                zeroize::Zeroizing::new(secret.to_string()),
            )),
            _ => None,
        };
        self.as_mut().rust_mut().pending_remember = pending;
        self.answer_secret(secret, false);
    }

    pub(super) fn submit_wallet_secret(
        self: Pin<&mut Self>,
        ticket: &QString,
        secret: &QString,
    ) -> bool {
        if self.secret_ticket() != ticket
            || self.rust().secret_answer.is_none()
            || *self.wallet_retry()
            || !self.wallet_reference_active(self.wallet_id())
        {
            return false;
        }
        self.answer_secret(secret, true);
        true
    }

    pub(super) fn answer_secret(mut self: Pin<&mut Self>, secret: &QString, from_wallet: bool) {
        let answer = self.as_mut().rust_mut().secret_answer.take();
        if let Some(answer) = answer {
            let _ = answer.send(Some(Secret {
                value: secret.to_string(),
                from_wallet,
            }));
        }
        self.set_secret_prompt(QString::default());
    }
}
