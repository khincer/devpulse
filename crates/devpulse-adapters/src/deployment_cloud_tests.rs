use super::*;

#[test]
fn vercel_endpoint_is_scoped_and_rejects_modified_identifiers() {
    let team = VercelLink {
        project_id: "prj_alpha".into(),
        org_id: "team_beta".into(),
    };
    assert_eq!(
        vercel_endpoint(&team).unwrap(),
        "/v6/deployments?projectId=prj_alpha&limit=50&teamId=team_beta"
    );
    let personal = VercelLink {
        project_id: "prj_alpha".into(),
        org_id: "user_beta".into(),
    };
    assert_eq!(
        vercel_endpoint(&personal).unwrap(),
        "/v6/deployments?projectId=prj_alpha&limit=50"
    );
    let modified = VercelLink {
        project_id: "prj_alpha&limit=900".into(),
        org_id: "team_beta".into(),
    };
    assert_eq!(
        vercel_endpoint(&modified),
        Err(ProviderError::InvalidResponse)
    );
}

#[test]
fn vercel_reads_a_deployment_without_retaining_unknown_metadata() {
    let data = br#"{"deployments":[{
        "uid":"dpl_fixture","name":"example","state":"READY","target":"production",
        "created":1735689600000,"url":"example-fixture.vercel.app",
        "meta":{"githubCommitSha":"abc012", "omit":"SECRET_SENTINEL"}
    }]}"#;
    let rows = parse_vercel(data).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.external_id, "dpl_fixture");
    assert_eq!(row.occurred_at.timestamp(), 1735689600);
    assert_eq!(row.environment.as_deref(), Some("production"));
    assert_eq!(row.revision.as_deref(), Some("abc012"));
    assert_eq!(
        row.url.as_deref(),
        Some("https://example-fixture.vercel.app")
    );
    assert!(!format!("{row:?}").contains("SECRET_SENTINEL"));
}

#[test]
fn railway_reads_created_at_and_only_retains_known_metadata() {
    let rows = parse_railway(
        br#"[{"id":"fixture","status":"SUCCESS","createdAt":"2025-01-01T00:00:00Z",
        "meta":{"commitHash":"c0ffee12","omit":"SECRET_SENTINEL"}}]"#,
        Some("staging"),
    )
    .unwrap();
    let row = &rows[0];
    assert_eq!(row.title, "Railway deployment");
    assert_eq!(row.occurred_at.timestamp(), 1735689600);
    assert_eq!(row.environment.as_deref(), Some("staging"));
    assert_eq!(row.revision.as_deref(), Some("c0ffee12"));
    assert!(!format!("{row:?}").contains("SECRET_SENTINEL"));
}

#[test]
fn railway_does_not_treat_an_ancestor_link_as_a_project_link() {
    let root = if cfg!(windows) {
        Path::new(r"C:\src\example")
    } else {
        Path::new("/src/example")
    };
    let from = if cfg!(windows) { r"C:\src" } else { "/src" };
    let link = serde_json::json!({"project":"id","service":"service","environment":"env"});
    let projects = BTreeMap::from([(from, link.clone())]);
    let config = serde_json::to_vec(&serde_json::json!({"projects": projects})).unwrap();
    assert!(matches!(
        railway_link(&config, root),
        Err(ProviderError::NotConfigured)
    ));
    let projects = BTreeMap::from([(root.to_str().unwrap(), link)]);
    let config = serde_json::to_vec(&serde_json::json!({"projects": projects})).unwrap();
    assert_eq!(railway_link(&config, root).unwrap().project, "id");
}

#[test]
fn aws_requires_a_valid_explicit_target() {
    let empty = br#"{"aws":{"profile":"local"}}"#;
    assert_eq!(
        parse_aws_scope(empty).err(),
        Some(ProviderError::NotConfigured)
    );
    let bad = br#"{"aws":{"cloudformation_stacks":["--endpoint-url=https://example.invalid"]}}"#;
    assert_eq!(
        parse_aws_scope(bad).err(),
        Some(ProviderError::InvalidResponse)
    );
    let valid = br#"{"aws":{"profile":"local","region":"us-west-2",
      "cloudformation_stacks":["dev-stack"],"ecs_services":[{"cluster":"blue","service":"api"}]}}"#;
    let scope = parse_aws_scope(valid).unwrap();
    assert_eq!(scope.region.as_deref(), Some("us-west-2"));
    assert_eq!(scope.ecs_services[0].service, "api");
}

#[test]
fn cloudformation_omits_child_resources_and_their_reasons() {
    let rows = parse_cloudformation(br#"{"StackEvents":[
        {"StackId":"stack-1","EventId":"event-1","StackName":"my-stack","LogicalResourceId":"my-stack",
         "PhysicalResourceId":"stack-1","ResourceType":"AWS::CloudFormation::Stack",
         "Timestamp":"2025-01-01T00:00:00Z","ResourceStatus":"UPDATE_COMPLETE"},
        {"StackId":"stack-1","EventId":"event-2","StackName":"my-stack","LogicalResourceId":"nested",
         "PhysicalResourceId":"stack-2","ResourceType":"AWS::CloudFormation::Stack",
         "Timestamp":"2025-01-01T00:00:00Z","ResourceStatus":"CREATE_COMPLETE",
         "ResourceStatusReason":"SECRET_SENTINEL"}
    ]}"#).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].external_id, "cfn:stack-1:event-1");
    assert_eq!(rows[0].title, "my-stack");
    assert!(!format!("{rows:?}").contains("SECRET_SENTINEL"));
}

#[test]
fn ecs_uses_the_deployment_creation_time_and_revision() {
    let rows = parse_ecs(br#"{"serviceDeployments":[{
        "serviceDeploymentArn":"arn:aws:ecs:us-west-2:123456789012:service-deployment/blue/api/v1",
        "serviceArn":"arn:aws:ecs:us-west-2:123456789012:service/blue/api",
        "createdAt":"2024-12-31T19:00:00-05:00","status":"SUCCESSFUL",
        "targetServiceRevisionArn":"arn:aws:ecs:us-west-2:123456789012:service-revision/blue/api/rev"
    }]}"#).unwrap();
    assert_eq!(rows[0].title, "api");
    assert_eq!(rows[0].occurred_at.timestamp(), 1735689600);
    assert!(rows[0].revision.as_deref().unwrap().ends_with("/rev"));
}
