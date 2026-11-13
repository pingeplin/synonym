use drive_model::{DriveError, DriveQuota, Quota};
use serde_json::{Value, json};
use syno_drive::{DriveClient, DriveConfig, Session};

use crate::mock_nas::{AUTH, INFO};
use crate::support::{Env, credentials, env};

type Change = dyn Fn(&mut Value);

fn home(quota: Value, used: Value) -> Value {
    json!({"share_list": [{"is_home": true, "quota": quota, "used": used}]})
}

async fn quota_of(data: Value) -> (Env, Result<Option<Quota>, DriveError>) {
    let env = env().await;
    env.nas.state().quota = data;
    let client = env.client().await;
    let result = client.quota().await;
    (env, result)
}

#[tokio::test]
async fn s48_quota_is_a_get_without_a_body_and_returns_the_home_entry() {
    let data = json!({"share_list": [
        {"name": "team", "is_home": false, "quota": 100, "used": 50, "share_quota": 0, "share_used": 9, "support_per_share_quota": true},
        {"name": "homes", "is_home": true, "quota": 4_194_304, "used": 1_258_291, "share_quota": 0, "share_used": 7, "support_per_share_quota": true},
    ]});

    let (env, result) = quota_of(data).await;

    assert_eq!(result, Ok(Some(Quota { quota_mb: 4_194_304, used_mb: 1_258_291 })));
    let requests = env.nas.requests_to(INFO, "quota");
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    let (sid, token) = env.nas.state().sessions.iter().next().map(|(s, t)| (s.clone(), t.clone())).unwrap();
    assert_eq!(request.http_method, "GET");
    assert_eq!(request.version, "2");
    for pair in ["api=SYNO.SynologyDrive.Info", "method=quota", "version=2", &format!("_sid={sid}")] {
        assert!(request.url.contains(pair), "the query string lacks {pair}");
    }
    assert_eq!(request.header("x-syno-token"), token);
    assert_eq!(request.body, "");
    assert!(!request.headers.contains_key("content-type"));
}

#[tokio::test]
async fn s48_measured_response_with_a_fractional_share_used() {
    let env = env().await;
    let client = env.client().await;

    let result = client.quota().await;

    assert_eq!(env.nas.state().quota["share_list"][0]["share_used"], json!(592093.25));
    assert_eq!(result, Ok(Some(Quota { quota_mb: 1024, used_mb: 0 })));
}

#[tokio::test]
async fn s49_no_quota_is_zero_and_keeps_the_usage() {
    let (_env, unused) = quota_of(home(json!(0), json!(0))).await;
    let (_env, used) = quota_of(home(json!(0), json!(300))).await;

    assert_eq!(unused, Ok(Some(Quota { quota_mb: 0, used_mb: 0 })));
    assert_eq!(used, Ok(Some(Quota { quota_mb: 0, used_mb: 300 })));
}

#[tokio::test]
async fn s50_sizes_may_have_a_fraction_or_be_numeric_strings() {
    let expected = Ok(Some(Quota { quota_mb: 2048, used_mb: 512 }));

    let (_env, fractions) = quota_of(home(json!(2048.9), json!(512.25))).await;
    let (_env, strings) = quota_of(home(json!("2048"), json!("512.5"))).await;

    assert_eq!(fractions, expected);
    assert_eq!(strings, expected);
}

#[tokio::test]
async fn s50_is_home_may_be_a_number_or_a_string_and_other_fields_may_be_absent() {
    for flag in [json!(1), json!("true"), json!("1")] {
        let data = json!({"share_list": [{"is_home": flag, "quota": 2048, "used": 512}]});

        let (_env, result) = quota_of(data.clone()).await;

        assert_eq!(result, Ok(Some(Quota { quota_mb: 2048, used_mb: 512 })), "{data}");
    }
}

#[tokio::test]
async fn s51_no_home_entry_is_none() {
    let other = |flag: Value| json!({"share_list": [{"is_home": flag, "quota": 100, "used": 50}]});
    let cases = [
        json!({"share_list": []}),
        other(json!(false)),
        json!({"share_list": [{"quota": 100, "used": 50}]}),
        other(json!(0)),
        other(json!("false")),
    ];
    for data in cases {
        let (_env, result) = quota_of(data.clone()).await;

        assert_eq!(result, Ok(None), "{data}");
    }
}

#[tokio::test]
async fn s52_unreadable_home_entry_is_an_error_and_never_zero() {
    let cases = [
        json!({"share_list": [{"is_home": true, "quota": 100}]}),
        home(json!("abc"), json!(50)),
        home(json!(-1), json!(50)),
        home(json!(100), Value::Null),
        json!({}),
        json!({"share_list": {"is_home": true, "quota": 100, "used": 50}}),
    ];
    for data in cases {
        let (env, result) = quota_of(data.clone()).await;

        match result {
            Err(DriveError::Network(message)) => {
                assert!(message.contains("SYNO.SynologyDrive.Info quota"), "{data}: {message}")
            }
            other => panic!("{data}: expected Network, got {other:?}"),
        }
        assert_eq!(env.nas.requests_to(INFO, "quota").len(), 1, "{data}");
    }
}

#[tokio::test]
async fn s55_codes_measured_for_files_mean_nothing_for_another_api() {
    let env = env().await;
    let client = env.client().await;

    for code in [1054, 1003] {
        env.nas.state().faults.api_error = Some((INFO, "quota", code));

        let result = client.quota().await;

        assert_eq!(result, Err(DriveError::Api { code, api: INFO.into(), method: "quota".into() }));
    }
}

#[tokio::test]
async fn s53_api_error_is_returned_without_a_retry() {
    let env = env().await;
    let client = env.client().await;
    env.transport.reset_counts();
    env.nas.state().faults.api_error = Some((INFO, "quota", 9999));

    let result = client.quota().await;

    assert_eq!(result, Err(DriveError::Api { code: 9999, api: INFO.into(), method: "quota".into() }));
    assert_eq!(env.nas.requests_to(INFO, "quota").len(), 1);
    assert_eq!(env.nas.requests_to(AUTH, "login").len(), 1);
    assert_eq!(env.transport.counts(), (1, 0));
}

#[tokio::test]
async fn s53_dropped_connection_is_a_network_error() {
    let env = env().await;
    let client = env.client().await;
    env.transport.reset_counts();
    env.nas.state().faults.drop_next = Some((INFO, "quota"));

    let result = client.quota().await;

    assert!(matches!(result, Err(DriveError::Network(_))), "{result:?}");
    assert_eq!(env.transport.counts(), (0, 1));
}

#[tokio::test]
async fn s54_nas_without_the_quota_api_connects_and_reports_none() {
    let absent = |info: &mut Value| {
        info.as_object_mut().unwrap().remove(INFO);
    };
    let too_old = |info: &mut Value| info[INFO]["maxVersion"] = json!(1);
    let too_new = |info: &mut Value| info[INFO]["minVersion"] = json!(3);
    let cases: [(&str, &Change); 3] = [("absent", &absent), ("max 1", &too_old), ("min 3", &too_new)];
    for (name, change) in cases {
        let env = env().await;
        env.nas.state().quota = home(json!(100), json!(50));
        change(&mut env.nas.state().api_info);
        let (session, _) = Session::connect(env.transport.clone(), credentials(), None).await.expect(name);
        let client = DriveClient::new(session, DriveConfig::default(), env.clock.clone());

        let result = client.quota().await;

        assert_eq!(result, Ok(None), "{name}");
        assert!(env.nas.requests_to(INFO, "quota").is_empty(), "{name}");
    }
}
