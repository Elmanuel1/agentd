use super::WebhookCommand;

fn parse(words: &[&str]) -> Result<WebhookCommand, String> {
    WebhookCommand::parse(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>())
}

#[test]
fn each_command_names_its_organization() {
    let create = parse(&["create", "--org", "org_a", "--url", "https://hooks.example.com/in"]).unwrap();
    assert_eq!(
        create,
        WebhookCommand::Create { org: "org_a".into(), url: "https://hooks.example.com/in".into(), id: None }
    );
    let named =
        parse(&["create", "--url", "https://h.example.com", "--id", "whep_1", "--org", "org_a"]).unwrap();
    assert!(matches!(named, WebhookCommand::Create { id: Some(ref id), .. } if id == "whep_1"));
    assert_eq!(parse(&["list", "--org", "org_a"]).unwrap(), WebhookCommand::List { org: "org_a".into() });
    assert_eq!(
        parse(&["disable", "--org", "org_a", "whep_1"]).unwrap(),
        WebhookCommand::Enabled { org: "org_a".into(), endpoint: "whep_1".into(), enabled: false }
    );
    assert_eq!(
        parse(&["enable", "--org", "org_a", "whep_1"]).unwrap(),
        WebhookCommand::Enabled { org: "org_a".into(), endpoint: "whep_1".into(), enabled: true }
    );
    assert_eq!(
        parse(&["delete", "--org", "org_a", "whep_1"]).unwrap(),
        WebhookCommand::Delete { org: "org_a".into(), endpoint: "whep_1".into() }
    );
    assert_eq!(
        parse(&["secrets", "create", "--org", "org_a", "whep_1"]).unwrap(),
        WebhookCommand::CreateSecret { org: "org_a".into(), endpoint: "whep_1".into() }
    );
    assert_eq!(
        parse(&["secrets", "list", "--org", "org_a", "whep_1"]).unwrap(),
        WebhookCommand::ListSecrets { org: "org_a".into(), endpoint: "whep_1".into() }
    );
    assert_eq!(
        parse(&["secrets", "delete", "--org", "org_a", "whep_1", "whsk_2"]).unwrap(),
        WebhookCommand::DeleteSecret {
            org: "org_a".into(),
            endpoint: "whep_1".into(),
            secret: "whsk_2".into()
        }
    );
}

#[test]
fn a_command_without_its_organization_or_url_is_refused() {
    assert_eq!(parse(&["list"]).unwrap_err(), "--org is required");
    assert_eq!(parse(&["create", "--org", "org_a"]).unwrap_err(), "--url is required");
    assert_eq!(parse(&["list", "--org"]).unwrap_err(), "--org needs a value");
    assert_eq!(parse(&["list", "--org", "o", "--name", "x"]).unwrap_err(), "unknown flag --name");
    assert_eq!(parse(&["rotate", "--org", "o", "whep_1"]).unwrap_err(), "unknown webhook-endpoints command");
}
