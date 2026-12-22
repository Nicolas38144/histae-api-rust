use std::{collections::BTreeMap, fmt, time::Duration};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_cbor_2::Value as CborValue;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use url::Url;
use webauthn_rs_core::{
    WebauthnCore,
    proto::{
        AttestationFormat, AttestationMetadata, AuthenticationState, AuthenticatorTransport,
        COSEAlgorithm, COSEKey, COSEKeyType, Credential, ParsedAttestation, ParsedAttestationData,
        PublicKeyCredential, RegisterPublicKeyCredential, RegisteredExtensions, RegistrationState,
        RequestRegistrationExtensions, UserVerificationPolicy,
    },
};

const STATE_VERSION: u8 = 1;
const STATE_ENGINE: &str = "webauthn-rs-core-0.5.5";
const MAX_STATE_BYTES: usize = 65_536;
const MAX_PUBLIC_KEY_BYTES: usize = 8_192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebauthnError {
    InvalidConfiguration,
    InvalidPayload,
    InvalidState,
    StateConsumed,
    UnsupportedCredential,
    VerificationFailed,
}

impl fmt::Display for WebauthnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidConfiguration => "invalid WebAuthn configuration",
            Self::InvalidPayload => "invalid WebAuthn payload",
            Self::InvalidState => "invalid WebAuthn ceremony state",
            Self::StateConsumed => "WebAuthn ceremony state was already consumed",
            Self::UnsupportedCredential => "unsupported WebAuthn credential",
            Self::VerificationFailed => "WebAuthn verification failed",
        })
    }
}

impl std::error::Error for WebauthnError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceType {
    SingleDevice,
    MultiDevice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCredential {
    pub credential_id: String,
    pub public_key: Vec<u8>,
    pub counter: u32,
    pub device_type: DeviceType,
    pub backed_up: bool,
    pub transports: Vec<String>,
    pub aaguid: Option<[u8; 16]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthenticationUpdate {
    pub counter: u32,
    pub device_type: DeviceType,
    pub backed_up: bool,
    pub user_verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingCredential {
    pub credential_id: String,
    pub transports: Vec<String>,
}

pub struct IssuedOptions {
    pub options: Value,
    pub state: CeremonyState,
    pub challenge_hash: [u8; 32],
}

pub struct CeremonyState {
    encoded: Option<Vec<u8>>,
}

impl CeremonyState {
    pub fn from_persisted(encoded: Vec<u8>) -> Result<Self, WebauthnError> {
        validate_state_bytes(&encoded)?;
        Ok(Self {
            encoded: Some(encoded),
        })
    }

    pub fn persisted(&self) -> Result<&[u8], WebauthnError> {
        self.encoded.as_deref().ok_or(WebauthnError::StateConsumed)
    }

    fn consume(&mut self, expected: CeremonyKind) -> Result<CeremonyPayload, WebauthnError> {
        let encoded = self.encoded.take().ok_or(WebauthnError::StateConsumed)?;
        let envelope: StateEnvelope =
            serde_json::from_slice(&encoded).map_err(|_| WebauthnError::InvalidState)?;
        if envelope.version != STATE_VERSION || envelope.engine != STATE_ENGINE {
            return Err(WebauthnError::InvalidState);
        }
        if envelope.payload.kind() != expected {
            return Err(WebauthnError::InvalidState);
        }
        Ok(envelope.payload)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CeremonyKind {
    Registration,
    Authentication,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateEnvelope {
    version: u8,
    engine: String,
    payload: CeremonyPayload,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "state", rename_all = "snake_case")]
enum CeremonyPayload {
    Registration(RegistrationState),
    Authentication(AuthenticationState),
}

impl CeremonyPayload {
    fn kind(&self) -> CeremonyKind {
        match self {
            Self::Registration(_) => CeremonyKind::Registration,
            Self::Authentication(_) => CeremonyKind::Authentication,
        }
    }
}

pub struct WebauthnVerifier {
    core: WebauthnCore,
}

impl WebauthnVerifier {
    pub fn new(
        rp_name: &str,
        rp_id: &str,
        origin: &str,
        timeout_millis: u64,
    ) -> Result<Self, WebauthnError> {
        if rp_name.is_empty() || rp_id.is_empty() || timeout_millis == 0 {
            return Err(WebauthnError::InvalidConfiguration);
        }
        u32::try_from(timeout_millis).map_err(|_| WebauthnError::InvalidConfiguration)?;
        let parsed_origin = Url::parse(origin).map_err(|_| WebauthnError::InvalidConfiguration)?;
        let valid_host = parsed_origin
            .host_str()
            .is_some_and(|host| host == rp_id || host.ends_with(&format!(".{rp_id}")));
        if !valid_host
            || parsed_origin.path() != "/"
            || parsed_origin.query().is_some()
            || parsed_origin.fragment().is_some()
        {
            return Err(WebauthnError::InvalidConfiguration);
        }
        Ok(Self {
            core: WebauthnCore::new_unsafe_experts_only(
                rp_name,
                rp_id,
                vec![parsed_origin],
                Duration::from_millis(timeout_millis),
                Some(false),
                Some(false),
            ),
        })
    }

    // Both challenge APIs bind the random challenge to the library's opaque
    // ceremony state. They expose no fallible RNG hook. Propagate their errors
    // and never mint a replacement challenge if OS entropy fails inside rand.
    pub fn start_registration(
        &self,
        user_id: [u8; 16],
        user_id_text: &str,
        existing: &[ExistingCredential],
    ) -> Result<IssuedOptions, WebauthnError> {
        let exclude_ids = existing
            .iter()
            .map(|credential| decode_credential_id(&credential.credential_id))
            .collect::<Result<Vec<_>, _>>()?;
        let extensions = RequestRegistrationExtensions {
            cred_protect: None,
            uvm: None,
            cred_props: Some(true),
            min_pin_length: None,
            hmac_create_secret: None,
        };
        let builder = self
            .core
            .new_challenge_register_builder(
                &user_id,
                &format!("admin:{user_id_text}"),
                "Histae administrator",
            )
            .map_err(|_| WebauthnError::InvalidConfiguration)?
            .attestation(Default::default())
            .user_verification_policy(UserVerificationPolicy::Required)
            .exclude_credentials(Some(exclude_ids))
            .extensions(Some(extensions))
            .credential_algorithms(vec![
                COSEAlgorithm::EDDSA,
                COSEAlgorithm::ES256,
                COSEAlgorithm::RS256,
            ])
            .require_resident_key(true)
            .reject_synchronised_authenticators(false)
            .hints(Some(Vec::new()));
        let (generated, state) = self
            .core
            .generate_challenge_register(builder)
            .map_err(|_| WebauthnError::InvalidConfiguration)?;
        let mut options =
            serde_json::to_value(generated.public_key).map_err(|_| WebauthnError::InvalidState)?;
        attach_excluded_transports(&mut options, existing)?;
        issue(options, CeremonyPayload::Registration(state))
    }

    // Same RNG boundary as registration. A locally generated substitute
    // would not be bound to the authentication state verified by the library.
    pub fn start_authentication(&self) -> Result<IssuedOptions, WebauthnError> {
        let builder = self
            .core
            .new_challenge_authenticate_builder(Vec::new(), Some(UserVerificationPolicy::Required))
            .map_err(|_| WebauthnError::InvalidConfiguration)?;
        let (generated, state) = self
            .core
            .generate_challenge_authenticate(builder)
            .map_err(|_| WebauthnError::InvalidConfiguration)?;
        let mut options =
            serde_json::to_value(generated.public_key).map_err(|_| WebauthnError::InvalidState)?;
        let object = options.as_object_mut().ok_or(WebauthnError::InvalidState)?;
        object.remove("allowCredentials");
        issue(options, CeremonyPayload::Authentication(state))
    }

    pub fn finish_registration(
        &self,
        response: Value,
        state: &mut CeremonyState,
    ) -> Result<StoredCredential, WebauthnError> {
        let payload = state.consume(CeremonyKind::Registration)?;
        validate_registration_payload(&response)?;
        let transports = registration_transports(&response)?;
        let aaguid = registration_aaguid(&response)?;
        let parsed: RegisterPublicKeyCredential =
            serde_json::from_value(response).map_err(|_| WebauthnError::InvalidPayload)?;
        let CeremonyPayload::Registration(registration_state) = payload else {
            return Err(WebauthnError::InvalidState);
        };
        let credential = self
            .core
            .register_credential(&parsed, &registration_state, None)
            .map_err(|_| WebauthnError::VerificationFailed)?;
        if !credential.user_verified {
            return Err(WebauthnError::VerificationFailed);
        }
        export_credential(&credential, transports, aaguid)
    }

    pub fn finish_authentication(
        &self,
        response: Value,
        stored: &StoredCredential,
        state: &mut CeremonyState,
    ) -> Result<AuthenticationUpdate, WebauthnError> {
        validate_authentication_payload(&response)?;
        let current_backup_eligible = authentication_backup_eligible(&response)?;
        let parsed: PublicKeyCredential =
            serde_json::from_value(response).map_err(|_| WebauthnError::InvalidPayload)?;
        if parsed.id != stored.credential_id {
            return Err(WebauthnError::VerificationFailed);
        }
        let payload = state.consume(CeremonyKind::Authentication)?;
        let CeremonyPayload::Authentication(mut authentication_state) = payload else {
            return Err(WebauthnError::InvalidState);
        };
        let credential = import_credential(stored, current_backup_eligible)?;
        authentication_state.set_allowed_credentials(vec![credential]);
        let result = self
            .core
            .authenticate_credential(&parsed, &authentication_state)
            .map_err(|_| WebauthnError::VerificationFailed)?;
        if !result.user_verified() {
            return Err(WebauthnError::VerificationFailed);
        }
        Ok(AuthenticationUpdate {
            counter: result.counter(),
            device_type: if result.backup_eligible() {
                DeviceType::MultiDevice
            } else {
                DeviceType::SingleDevice
            },
            backed_up: result.backup_state(),
            user_verified: result.user_verified(),
        })
    }
}

fn issue(options: Value, payload: CeremonyPayload) -> Result<IssuedOptions, WebauthnError> {
    let challenge = options
        .get("challenge")
        .and_then(Value::as_str)
        .ok_or(WebauthnError::InvalidState)?;
    let challenge_hash: [u8; 32] = Sha256::digest(challenge.as_bytes()).into();
    let encoded = serde_json::to_vec(&StateEnvelope {
        version: STATE_VERSION,
        engine: STATE_ENGINE.to_owned(),
        payload,
    })
    .map_err(|_| WebauthnError::InvalidState)?;
    validate_state_bytes(&encoded)?;
    Ok(IssuedOptions {
        options,
        state: CeremonyState {
            encoded: Some(encoded),
        },
        challenge_hash,
    })
}

fn validate_state_bytes(encoded: &[u8]) -> Result<(), WebauthnError> {
    if encoded.is_empty() || encoded.len() > MAX_STATE_BYTES {
        return Err(WebauthnError::InvalidState);
    }
    let envelope: StateEnvelope =
        serde_json::from_slice(encoded).map_err(|_| WebauthnError::InvalidState)?;
    if envelope.version != STATE_VERSION || envelope.engine != STATE_ENGINE {
        return Err(WebauthnError::InvalidState);
    }
    Ok(())
}

fn attach_excluded_transports(
    options: &mut Value,
    existing: &[ExistingCredential],
) -> Result<(), WebauthnError> {
    let exclusions = options
        .get_mut("excludeCredentials")
        .and_then(Value::as_array_mut)
        .ok_or(WebauthnError::InvalidState)?;
    if exclusions.len() != existing.len() {
        return Err(WebauthnError::InvalidState);
    }
    for (descriptor, credential) in exclusions.iter_mut().zip(existing) {
        validate_transports(&credential.transports)?;
        let object = descriptor
            .as_object_mut()
            .ok_or(WebauthnError::InvalidState)?;
        object.insert(
            "transports".to_owned(),
            Value::Array(
                credential
                    .transports
                    .iter()
                    .cloned()
                    .map(Value::String)
                    .collect(),
            ),
        );
    }
    Ok(())
}

fn export_credential(
    credential: &Credential,
    transports: Vec<String>,
    aaguid: Option<[u8; 16]>,
) -> Result<StoredCredential, WebauthnError> {
    Ok(StoredCredential {
        credential_id: URL_SAFE_NO_PAD.encode(credential.cred_id.as_slice()),
        public_key: encode_cose_key(&credential.cred)?,
        counter: credential.counter,
        device_type: if credential.backup_eligible {
            DeviceType::MultiDevice
        } else {
            DeviceType::SingleDevice
        },
        backed_up: credential.backup_state,
        transports,
        aaguid,
    })
}

fn import_credential(
    stored: &StoredCredential,
    current_backup_eligible: bool,
) -> Result<Credential, WebauthnError> {
    if stored.public_key.is_empty() || stored.public_key.len() > MAX_PUBLIC_KEY_BYTES {
        return Err(WebauthnError::UnsupportedCredential);
    }
    let value: CborValue = serde_cbor_2::from_slice(&stored.public_key)
        .map_err(|_| WebauthnError::UnsupportedCredential)?;
    let key = COSEKey::try_from(&value).map_err(|_| WebauthnError::UnsupportedCredential)?;
    let credential_id = decode_credential_id(&stored.credential_id)?;
    Ok(Credential {
        cred_id: credential_id,
        cred: key,
        counter: stored.counter,
        transports: supported_transports(&stored.transports),
        user_verified: true,
        backup_eligible: current_backup_eligible,
        backup_state: stored.backed_up,
        registration_policy: UserVerificationPolicy::Required,
        extensions: RegisteredExtensions::none(),
        attestation: ParsedAttestation {
            data: ParsedAttestationData::None,
            metadata: AttestationMetadata::None,
        },
        attestation_format: AttestationFormat::None,
    })
}

fn encode_cose_key(key: &COSEKey) -> Result<Vec<u8>, WebauthnError> {
    let mut fields = BTreeMap::new();
    let algorithm = key.type_ as i32 as i128;
    fields.insert(CborValue::Integer(3), CborValue::Integer(algorithm));
    match &key.key {
        COSEKeyType::EC_OKP(value) => {
            fields.insert(CborValue::Integer(1), CborValue::Integer(1));
            fields.insert(
                CborValue::Integer(-1),
                CborValue::Integer(value.curve.clone() as i128),
            );
            fields.insert(
                CborValue::Integer(-2),
                CborValue::Bytes(value.x.as_slice().to_vec()),
            );
        }
        COSEKeyType::EC_EC2(value) => {
            fields.insert(CborValue::Integer(1), CborValue::Integer(2));
            fields.insert(
                CborValue::Integer(-1),
                CborValue::Integer(value.curve.clone() as i128),
            );
            fields.insert(
                CborValue::Integer(-2),
                CborValue::Bytes(value.x.as_slice().to_vec()),
            );
            fields.insert(
                CborValue::Integer(-3),
                CborValue::Bytes(value.y.as_slice().to_vec()),
            );
        }
        COSEKeyType::RSA(value) => {
            fields.insert(CborValue::Integer(1), CborValue::Integer(3));
            fields.insert(
                CborValue::Integer(-1),
                CborValue::Bytes(value.n.as_slice().to_vec()),
            );
            fields.insert(CborValue::Integer(-2), CborValue::Bytes(value.e.to_vec()));
        }
    }
    serde_cbor_2::to_vec(&CborValue::Map(fields)).map_err(|_| WebauthnError::UnsupportedCredential)
}

fn decode_credential_id(
    value: &str,
) -> Result<webauthn_rs_core::proto::CredentialID, WebauthnError> {
    validate_encoded(value, 2_048)?;
    URL_SAFE_NO_PAD
        .decode(value)
        .map(Into::into)
        .map_err(|_| WebauthnError::InvalidPayload)
}

fn supported_transports(values: &[String]) -> Option<Vec<AuthenticatorTransport>> {
    let transports = values
        .iter()
        .filter_map(|value| match value.as_str() {
            "ble" => Some(AuthenticatorTransport::Ble),
            "cable" | "hybrid" => Some(AuthenticatorTransport::Hybrid),
            "internal" => Some(AuthenticatorTransport::Internal),
            "nfc" => Some(AuthenticatorTransport::Nfc),
            "usb" => Some(AuthenticatorTransport::Usb),
            "smart-card" => None,
            _ => None,
        })
        .collect::<Vec<_>>();
    (!transports.is_empty()).then_some(transports)
}

fn registration_transports(response: &Value) -> Result<Vec<String>, WebauthnError> {
    let Some(values) = response
        .get("response")
        .and_then(|value| value.get("transports"))
    else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for value in values.as_array().ok_or(WebauthnError::InvalidPayload)? {
        let transport = value
            .as_str()
            .ok_or(WebauthnError::InvalidPayload)?
            .to_owned();
        if !result.contains(&transport) {
            result.push(transport);
        }
    }
    Ok(result)
}

fn registration_aaguid(response: &Value) -> Result<Option<[u8; 16]>, WebauthnError> {
    let encoded = response
        .get("response")
        .and_then(|value| value.get("attestationObject"))
        .and_then(Value::as_str)
        .ok_or(WebauthnError::InvalidPayload)?;
    let attestation = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| WebauthnError::InvalidPayload)?;
    let value: CborValue =
        serde_cbor_2::from_slice(&attestation).map_err(|_| WebauthnError::InvalidPayload)?;
    let CborValue::Map(fields) = value else {
        return Err(WebauthnError::InvalidPayload);
    };
    let auth_data = fields
        .get(&CborValue::Text("authData".to_owned()))
        .and_then(|value| match value {
            CborValue::Bytes(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .ok_or(WebauthnError::InvalidPayload)?;
    if auth_data.get(32).is_none_or(|flags| flags & 0x40 == 0) {
        return Err(WebauthnError::InvalidPayload);
    }
    let aaguid = auth_data
        .get(37..53)
        .and_then(|id| id.try_into().ok())
        .ok_or(WebauthnError::InvalidPayload)?;
    Ok(Some(aaguid))
}

fn authentication_backup_eligible(response: &Value) -> Result<bool, WebauthnError> {
    let encoded = response
        .get("response")
        .and_then(|value| value.get("authenticatorData"))
        .and_then(Value::as_str)
        .ok_or(WebauthnError::InvalidPayload)?;
    let auth_data = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| WebauthnError::InvalidPayload)?;
    if auth_data.len() < 37 {
        return Err(WebauthnError::InvalidPayload);
    }
    auth_data
        .get(32)
        .map(|flags| flags & 0x08 != 0)
        .ok_or(WebauthnError::InvalidPayload)
}

pub fn validate_registration_payload(value: &Value) -> Result<(), WebauthnError> {
    let object = credential_object(value)?;
    exact_keys(
        object,
        &[
            "id",
            "rawId",
            "type",
            "response",
            "authenticatorAttachment",
            "clientExtensionResults",
        ],
    )?;
    validate_common_credential(object)?;
    let response = object
        .get("response")
        .and_then(Value::as_object)
        .ok_or(WebauthnError::InvalidPayload)?;
    exact_keys(
        response,
        &[
            "clientDataJSON",
            "attestationObject",
            "authenticatorData",
            "transports",
            "publicKeyAlgorithm",
            "publicKey",
        ],
    )?;
    validate_encoded_field(response, "clientDataJSON", 16_384, true)?;
    validate_encoded_field(response, "attestationObject", 131_072, true)?;
    validate_encoded_field(response, "authenticatorData", 16_384, false)?;
    validate_encoded_field(response, "publicKey", 16_384, false)?;
    if let Some(value) = response.get("publicKeyAlgorithm")
        && !value.is_i64()
        && !value.is_u64()
    {
        return Err(WebauthnError::InvalidPayload);
    }
    if let Some(transports) = response.get("transports") {
        let values = transports.as_array().ok_or(WebauthnError::InvalidPayload)?;
        if values.len() > 7 {
            return Err(WebauthnError::InvalidPayload);
        }
        let values = values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or(WebauthnError::InvalidPayload)
            })
            .collect::<Result<Vec<_>, _>>()?;
        validate_transports(&values)?;
    }
    Ok(())
}

pub fn validate_authentication_payload(value: &Value) -> Result<(), WebauthnError> {
    let object = credential_object(value)?;
    exact_keys(
        object,
        &[
            "id",
            "rawId",
            "type",
            "response",
            "authenticatorAttachment",
            "clientExtensionResults",
        ],
    )?;
    validate_common_credential(object)?;
    let response = object
        .get("response")
        .and_then(Value::as_object)
        .ok_or(WebauthnError::InvalidPayload)?;
    exact_keys(
        response,
        &[
            "clientDataJSON",
            "authenticatorData",
            "signature",
            "userHandle",
        ],
    )?;
    validate_encoded_field(response, "clientDataJSON", 16_384, true)?;
    validate_encoded_field(response, "authenticatorData", 16_384, true)?;
    validate_encoded_field(response, "signature", 16_384, true)?;
    if !matches!(response.get("userHandle"), None | Some(Value::Null)) {
        validate_encoded_field(response, "userHandle", 2_048, true)?;
    }
    Ok(())
}

fn credential_object(value: &Value) -> Result<&Map<String, Value>, WebauthnError> {
    value.as_object().ok_or(WebauthnError::InvalidPayload)
}

fn validate_common_credential(object: &Map<String, Value>) -> Result<(), WebauthnError> {
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .ok_or(WebauthnError::InvalidPayload)?;
    let raw_id = object
        .get("rawId")
        .and_then(Value::as_str)
        .ok_or(WebauthnError::InvalidPayload)?;
    validate_encoded(id, 2_048)?;
    validate_encoded(raw_id, 2_048)?;
    if id != raw_id || object.get("type").and_then(Value::as_str) != Some("public-key") {
        return Err(WebauthnError::InvalidPayload);
    }
    if let Some(attachment) = object.get("authenticatorAttachment")
        && !matches!(attachment.as_str(), Some("cross-platform" | "platform"))
    {
        return Err(WebauthnError::InvalidPayload);
    }
    let extensions = object
        .get("clientExtensionResults")
        .and_then(Value::as_object)
        .ok_or(WebauthnError::InvalidPayload)?;
    if serde_json::to_vec(extensions)
        .map_err(|_| WebauthnError::InvalidPayload)?
        .len()
        > 8_192
    {
        return Err(WebauthnError::InvalidPayload);
    }
    Ok(())
}

fn validate_encoded_field(
    object: &Map<String, Value>,
    key: &str,
    max_length: usize,
    required: bool,
) -> Result<(), WebauthnError> {
    match object.get(key) {
        Some(Value::String(value)) => validate_encoded(value, max_length),
        None if !required => Ok(()),
        _ => Err(WebauthnError::InvalidPayload),
    }
}

fn validate_encoded(value: &str, max_length: usize) -> Result<(), WebauthnError> {
    if value.is_empty()
        || value.len() > max_length
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(WebauthnError::InvalidPayload);
    }
    Ok(())
}

fn exact_keys(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), WebauthnError> {
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(WebauthnError::InvalidPayload);
    }
    Ok(())
}

fn validate_transports(values: &[String]) -> Result<(), WebauthnError> {
    if values.len() > 7
        || values.iter().any(|value| {
            !matches!(
                value.as_str(),
                "ble" | "cable" | "hybrid" | "internal" | "nfc" | "smart-card" | "usb"
            )
        })
    {
        return Err(WebauthnError::InvalidPayload);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_authenticator_data_and_malformed_cbor_are_invalid_payloads() {
        for size in [0, 32, 33, 36] {
            let input = serde_json::json!({"response": {
                "authenticatorData": URL_SAFE_NO_PAD.encode(vec![0; size])
            }});
            assert_eq!(
                authentication_backup_eligible(&input),
                Err(WebauthnError::InvalidPayload)
            );
        }
        let truncated = CborValue::Map(BTreeMap::from([(
            CborValue::Text("authData".into()),
            CborValue::Bytes(vec![0x40; 52]),
        )]));
        for bytes in [vec![0xff], serde_cbor_2::to_vec(&truncated).unwrap()] {
            let input = serde_json::json!({"response": {
                "attestationObject": URL_SAFE_NO_PAD.encode(bytes)
            }});
            assert_eq!(
                registration_aaguid(&input),
                Err(WebauthnError::InvalidPayload)
            );
        }
    }

    #[test]
    fn accepts_an_origin_under_the_configured_rp_id() {
        assert!(
            WebauthnVerifier::new("Histae", "example.com", "https://example.com", 300_000).is_ok()
        );
        assert!(
            WebauthnVerifier::new(
                "Histae",
                "example.com",
                "https://admin.example.com",
                300_000
            )
            .is_ok()
        );
        assert!(
            WebauthnVerifier::new("Histae", "example.com", "https://badexample.com", 300_000)
                .is_err()
        );
    }
}
