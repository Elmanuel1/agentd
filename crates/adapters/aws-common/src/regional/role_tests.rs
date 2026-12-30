//! The role a client calls as, assumed at a stand-in STS.

use std::sync::{Arc, Mutex};

use aws_credential_types::Credentials;
use aws_credential_types::provider::ProvideCredentials;
use aws_smithy_runtime_api::client::http::{
    HttpConnector, HttpConnectorFuture, SharedHttpConnector, http_client_fn,
};
use aws_smithy_runtime_api::client::orchestrator::{HttpRequest, HttpResponse};

use super::*;

const ASSUMED: &str = r#"<AssumeRoleResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/"><AssumeRoleResult>
    <AssumedRoleUser><AssumedRoleId>AROA:agentd</AssumedRoleId><Arn>arn:aws:sts::111122223333:assumed-role/r/agentd</Arn></AssumedRoleUser>
    <Credentials><AccessKeyId>ROLEKEY</AccessKeyId><SecretAccessKey>s</SecretAccessKey><SessionToken>t</SessionToken>
    <Expiration>2099-01-01T00:00:00Z</Expiration></Credentials></AssumeRoleResult></AssumeRoleResponse>"#;

/// Assumes every role, keeping each request's address, signature and body.
#[derive(Debug, Clone, Default)]
struct Sts(Arc<Mutex<Vec<[String; 3]>>>);

impl HttpConnector for Sts {
    fn call(&self, request: HttpRequest) -> HttpConnectorFuture {
        let signature = request.headers().get("authorization").unwrap_or_default().to_owned();
        let body = String::from_utf8_lossy(request.body().bytes().unwrap_or_default()).into_owned();
        self.0.lock().unwrap().push([request.uri().to_owned(), signature, body]);
        HttpConnectorFuture::ready(Ok(HttpResponse::new(200_u16.try_into().unwrap(), ASSUMED.into())))
    }
}

#[tokio::test]
async fn br_11_br_12_the_role_is_assumed_with_the_chain_s_credentials_in_the_region_named() {
    let sts = Sts::default();
    let connector = SharedHttpConnector::new(sts.clone());
    let chain = SharedCredentialsProvider::new(Credentials::new("CHAINKEY", "s", None, None, "test"));
    let loaded = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::from_static("eu-west-2"))
        .endpoint_url("http://localstack:4566")
        .http_client(http_client_fn(move |_, _| connector.clone()))
        .credentials_provider(chain)
        .load()
        .await;
    let config = over(loaded, Some("arn:aws:iam::111122223333:role/r")).await;
    let signs_as = config.client.credentials_provider().unwrap().provide_credentials().await.unwrap();
    assert_eq!((signs_as.access_key_id(), signs_as.session_token()), ("ROLEKEY", Some("t")));
    let base = config.base.unwrap().provide_credentials().await.unwrap();
    assert_eq!(base.access_key_id(), "CHAINKEY");
    let asked = sts.0.lock().unwrap().clone();
    let [[uri, signature, body]] = asked.as_slice() else { panic!("{asked:?}") };
    assert_eq!(uri, "https://sts.eu-west-2.amazonaws.com/");
    assert!(signature.contains("Credential=CHAINKEY/"), "{signature}");
    assert!(signature.contains("/eu-west-2/sts/aws4_request"), "{signature}");
    assert!(body.contains("RoleArn=arn%3Aaws%3Aiam%3A%3A111122223333%3Arole%2Fr"), "{body}");
}
