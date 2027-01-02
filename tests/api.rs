use std::collections::HashMap;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use http_body_util::BodyExt;
use prowlarr_rs::bootstrap;
use prowlarr_rs::build_app;
use prowlarr_rs::db;
use serde_json::{Value, json};
use tower::ServiceExt;

const API_KEY: &str = "test-api-key";

const CAPS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<caps><server title="Mock Indexer"/></caps>"#;

const NEWZNAB_RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
  <channel>
    <title>Mock Newznab</title>
    <item>
      <title>The Matrix &amp; Reloaded</title>
      <guid isPermaLink="false">mock-release-1</guid>
      <link>https://indexer.example/download/1</link>
      <comments>https://indexer.example/details/1</comments>
      <pubDate>Wed, 24 Dec 2026 12:00:00 +0000</pubDate>
      <enclosure url="https://indexer.example/nzb/1" length="123456" type="application/x-nzb"/>
      <newznab:attr name="category" value="2000"/>
      <newznab:attr name="category" value="2040"/>
      <newznab:attr name="size" value="123456"/>
    </item>
  </channel>
</rss>"#;

const TORZNAB_RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed">
  <channel>
    <title>Mock Torznab</title>
    <item>
      <title>Matrix Torrent 1080p</title>
      <guid>mock-torrent-1</guid>
      <link>https://tracker.example/torrent/1</link>
      <torznab:attr name="category" value="2000"/>
      <torznab:attr name="size" value="987654"/>
      <torznab:attr name="seeders" value="15"/>
      <torznab:attr name="leechers" value="4"/>
      <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:abc&amp;dn=Example"/>
    </item>
  </channel>
</rss>"#;

const EMPTY_RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel></channel></rss>"#;

fn authed(builder: axum::http::request::Builder) -> axum::http::request::Builder {
    builder.header("x-api-key", API_KEY)
}

async fn test_app() -> Router {
    test_app_with_external_url(None).await
}

async fn test_app_with_external_url(external_url: Option<&str>) -> Router {
    let pool = db::connect_memory().await.expect("in-memory database");
    let state = bootstrap::sqlite_state(pool, Some(API_KEY.to_string()), false)
        .await
        .with_external_url(external_url.map(str::to_string));
    build_app(state)
}

async fn response_json(response: Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json response")
}

async fn start_mock(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock indexer");
    let address = listener.local_addr().expect("mock address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}/api")
}

fn xml_response(status: StatusCode, body: &'static str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn newznab_mock(Query(params): Query<HashMap<String, String>>) -> Response {
    match params.get("t").map(String::as_str) {
        Some("caps") => xml_response(StatusCode::OK, CAPS_XML),
        Some("search") => {
            if params.get("q").map(String::as_str) == Some("matrix") {
                xml_response(StatusCode::OK, NEWZNAB_RSS)
            } else {
                xml_response(StatusCode::OK, EMPTY_RSS)
            }
        }
        _ => (StatusCode::BAD_REQUEST, "unexpected request type").into_response(),
    }
}

async fn torznab_mock(Query(params): Query<HashMap<String, String>>) -> Response {
    match params.get("t").map(String::as_str) {
        Some("caps") => xml_response(StatusCode::OK, CAPS_XML),
        Some("search") => xml_response(StatusCode::OK, TORZNAB_RSS),
        _ => (StatusCode::BAD_REQUEST, "unexpected request type").into_response(),
    }
}

async fn failing_mock() -> Response {
    xml_response(StatusCode::INTERNAL_SERVER_ERROR, "")
}

async fn error_xml_mock() -> Response {
    xml_response(
        StatusCode::OK,
        r#"<error code="100" description="Incorrect user credentials"/>"#,
    )
}

async fn no_query_mock(Query(params): Query<HashMap<String, String>>) -> Response {
    match params.get("t").map(String::as_str) {
        Some("caps") => xml_response(StatusCode::BAD_REQUEST, "bad caps"),
        _ => xml_response(StatusCode::OK, EMPTY_RSS),
    }
}

async fn create_indexer(app: &Router, name: &str, implementation: &str, base_url: &str) -> Value {
    let response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": name,
                        "implementation": implementation,
                        "baseUrl": base_url,
                        "apiKey": "secret-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    response_json(response).await
}

async fn search(app: &Router, uri: &str) -> Response {
    app.clone()
        .oneshot(
            authed(Request::builder())
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn system_status_matches_prowlarr_v1_resource() {
    let app = test_app().await;
    let response = app
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/system/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["appName"], "Prowlarr");
    assert_eq!(body["instanceName"], "prowlarr-rs");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["databaseType"], "sqLite");
    assert_eq!(body["authentication"], "forms");
    assert_eq!(body["migrationVersion"], 8);
    assert_eq!(body["mode"], "console");
    assert_eq!(body["runtimeName"], "rust");
    assert_eq!(body["isLinux"], cfg!(target_os = "linux"));
    assert!(body["startTime"].is_string());
}

#[tokio::test]
async fn indexer_crud_masks_secrets_and_uses_validation_arrays() {
    let app = test_app().await;

    let masked_create = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Masked","implementation":"newznab","baseUrl":"https://indexer.example/api","apiKey":"********"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(masked_create.status(), StatusCode::BAD_REQUEST);
    let masked_errors = response_json(masked_create).await;
    assert!(masked_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "apiKey"
            && error["errorMessage"] == "Enter the API key; the masked value cannot be used"
    }));

    let create_response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Example Newznab","implementation":"newznab","baseUrl":"https://indexer.example/api/","apiKey":"secret-key","categories":[5000,2000],"priority":10}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(create_response.status(), StatusCode::CREATED);
    let location = create_response
        .headers()
        .get(header::LOCATION)
        .expect("location header")
        .to_str()
        .unwrap()
        .to_string();
    let indexer = response_json(create_response).await;
    assert_eq!(indexer["name"], "Example Newznab");
    assert_eq!(indexer["implementation"], "newznab");
    assert_eq!(indexer["implementationName"], "Newznab");
    assert_eq!(indexer["configContract"], "NewznabSettings");
    assert_eq!(indexer["protocol"], "usenet");
    assert_eq!(indexer["baseUrl"], "https://indexer.example/api");
    assert_eq!(indexer["apiKey"], "********");
    assert_eq!(indexer["categories"], json!([2000, 5000]));
    assert_eq!(indexer["enable"], true);
    assert_eq!(indexer["priority"], 10);
    assert_eq!(indexer["appProfileId"], 1);
    assert_eq!(indexer["tags"], json!([]));
    let id = indexer["id"].as_i64().unwrap();
    assert_eq!(location, format!("/api/v1/indexer/{id}"));

    let duplicate_response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"example newznab","implementation":"torznab","baseUrl":"https://indexer.example","apiKey":"x"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(duplicate_response.status(), StatusCode::BAD_REQUEST);
    let duplicate_errors = response_json(duplicate_response).await;
    assert!(duplicate_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "name"
            && error["errorMessage"] == "An indexer with this name already exists"
    }));

    // Placeholder keeps the stored secret; partial updates preserve omitted fields.
    let update_response = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Example Torznab","implementation":"torznab","apiKey":"********","enable":false}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(update_response.status(), StatusCode::ACCEPTED);
    let updated = response_json(update_response).await;
    assert_eq!(updated["name"], "Example Torznab");
    assert_eq!(updated["implementation"], "torznab");
    assert_eq!(updated["protocol"], "torrent");
    assert_eq!(updated["baseUrl"], "https://indexer.example/api");
    assert_eq!(updated["enable"], false);
    assert_eq!(updated["categories"], json!([2000, 5000]));

    let list_response = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/indexer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_response.status(), StatusCode::OK);
    assert_eq!(
        response_json(list_response).await.as_array().unwrap().len(),
        1
    );

    let delete_response = app
        .clone()
        .oneshot(
            authed(Request::delete(format!("/api/v1/indexer/{id}")))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delete_response.status(), StatusCode::OK);

    let missing_response = app
        .oneshot(
            authed(Request::builder())
                .uri(format!("/api/v1/indexer/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn indexer_validation_returns_prowlarr_style_failure_array() {
    let app = test_app().await;
    let response = app
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"  ","implementation":"nope","protocol":"bad","baseUrl":"ftp://user:pass@example","apiKey":"","categories":[-1],"priority":0,"appProfileId":0}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(response).await;
    let errors = errors.as_array().unwrap();
    for property in [
        "name",
        "implementation",
        "protocol",
        "baseUrl",
        "apiKey",
        "categories",
        "priority",
        "appProfileId",
    ] {
        assert!(
            errors
                .iter()
                .any(|error| error["propertyName"] == property && error["severity"] == "error"),
            "missing validation error for {property}"
        );
    }
}

#[tokio::test]
async fn indexer_test_schema_cardigann_and_search_validation() {
    let app = test_app().await;

    let schema_response = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/indexer/schema")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(schema_response.status(), StatusCode::OK);
    let schema = response_json(schema_response).await;
    assert_eq!(schema.as_array().unwrap().len(), 3);
    assert_eq!(schema[0]["implementation"], "newznab");

    let cardigann_test = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Definition","implementation":"cardigann","baseUrl":"https://example.test/api","apiKey":"key"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cardigann_test.status(), StatusCode::OK);
    let body = response_json(cardigann_test).await;
    assert_eq!(body["valid"], true);
    assert_eq!(body["tested"], false);

    let empty_search = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(empty_search.status(), StatusCode::OK);
    assert_eq!(response_json(empty_search).await, json!([]));

    let missing_query = search(&app, "/api/v1/search").await;
    assert_eq!(missing_query.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(missing_query).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "query" && error["errorMessage"] == "Search query is required"
    }));

    let invalid_filter = search(&app, "/api/v1/search?query=matrix&indexerIds=abc").await;
    assert_eq!(invalid_filter.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(invalid_filter).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "indexerIds"
            && error["errorMessage"] == "Indexer ids must be positive integers"
    }));
}

#[tokio::test]
async fn indexer_test_checks_remote_caps_and_reports_failures() {
    let app = test_app().await;
    let mock_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;

    let success = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Mock",
                        "implementation": "newznab",
                        "baseUrl": mock_url,
                        "apiKey": "key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(success.status(), StatusCode::OK);
    let body = response_json(success).await;
    assert_eq!(body["valid"], true);
    assert_eq!(body["tested"], true);
    assert_eq!(body["message"], "Connection successful");

    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    let failure = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Failing",
                        "implementation": "newznab",
                        "baseUrl": failing_url,
                        "apiKey": "key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(failure.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(failure).await;
    let error = errors
        .as_array()
        .unwrap()
        .iter()
        .find(|error| error["propertyName"] == "baseUrl")
        .expect("baseUrl error");
    assert!(error["errorMessage"].as_str().unwrap().contains("HTTP 500"));

    let error_xml_url = start_mock(Router::new().route("/api", get(error_xml_mock))).await;
    let error_xml = app
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Error XML",
                        "implementation": "newznab",
                        "baseUrl": error_xml_url,
                        "apiKey": "key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(error_xml.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(error_xml).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["errorMessage"]
            .as_str()
            .unwrap()
            .contains("indexer returned error 100")
    }));
}

#[tokio::test]
async fn search_fetches_and_parses_newznab_releases() {
    let app = test_app().await;
    let mock_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let indexer = create_indexer(&app, "Mock Newznab", "newznab", &mock_url).await;
    let indexer_id = indexer["id"].as_i64().unwrap();

    let response = search(&app, "/api/v1/search?query=matrix&limit=25&offset=5").await;
    assert_eq!(response.status(), StatusCode::OK);
    let reviews = response_json(response).await;
    let releases = reviews.as_array().unwrap();
    assert_eq!(releases.len(), 1);
    let release = &releases[0];
    assert_eq!(release["title"], "The Matrix & Reloaded");
    assert_eq!(release["guid"], "mock-release-1");
    assert_eq!(release["indexerId"], indexer_id);
    assert_eq!(release["indexer"], "Mock Newznab");
    assert_eq!(release["protocol"], "usenet");
    assert_eq!(release["size"], 123456);
    assert_eq!(release["downloadUrl"], "https://indexer.example/nzb/1");
    assert_eq!(release["infoUrl"], "https://indexer.example/details/1");
    assert_eq!(release["commentUrl"], "https://indexer.example/details/1");
    assert_eq!(release["publishDate"], "Wed, 24 Dec 2026 12:00:00 +0000");
    assert_eq!(release["categories"], json!([2000, 2040]));
    assert!(release["seeders"].is_null());
    assert!(release["leechers"].is_null());

    let filtered = search(
        &app,
        &format!("/api/v1/search?query=matrix&indexerIds={indexer_id}"),
    )
    .await;
    assert_eq!(filtered.status(), StatusCode::OK);
    assert_eq!(response_json(filtered).await.as_array().unwrap().len(), 1);

    let unmatched_filter = search(&app, "/api/v1/search?query=matrix&indexerIds=9999").await;
    assert_eq!(unmatched_filter.status(), StatusCode::OK);
    assert_eq!(response_json(unmatched_filter).await, json!([]));
}

#[tokio::test]
async fn search_fetches_and_parses_torznab_torrents() {
    let app = test_app().await;
    let mock_url = start_mock(Router::new().route("/api", get(torznab_mock))).await;
    let indexer = create_indexer(&app, "Mock Torznab", "torznab", &mock_url).await;
    let indexer_id = indexer["id"].as_i64().unwrap();

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    let release = &body.as_array().unwrap()[0];
    assert_eq!(release["title"], "Matrix Torrent 1080p");
    assert_eq!(release["guid"], "mock-torrent-1");
    assert_eq!(release["indexerId"], indexer_id);
    assert_eq!(release["protocol"], "torrent");
    assert_eq!(release["size"], 987654);
    assert_eq!(release["seeders"], 15);
    assert_eq!(release["leechers"], 4);
    assert_eq!(release["magnetUrl"], "magnet:?xt=urn:btih:abc&dn=Example");
    assert_eq!(release["categories"], json!([2000]));
}

#[tokio::test]
async fn search_returns_partial_results_when_one_indexer_fails() {
    let app = test_app().await;
    let working_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    create_indexer(&app, "Working", "newznab", &working_url).await;
    create_indexer(&app, "Failing", "newznab", &failing_url).await;

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    let releases = body.as_array().unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0]["indexer"], "Working");
}

#[tokio::test]
async fn search_returns_bad_gateway_when_all_indexers_fail() {
    let app = test_app().await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    create_indexer(&app, "Failing", "newznab", &failing_url).await;

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = response_json(response).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("search failed: Failing: indexer returned HTTP 500")
    );

    let no_caps_url = start_mock(Router::new().route("/api", get(no_query_mock))).await;
    let app = test_app().await;
    create_indexer(&app, "Empty", "newznab", &no_caps_url).await;
    let empty = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(empty.status(), StatusCode::OK);
    assert_eq!(response_json(empty).await, json!([]));
}

#[tokio::test]
async fn search_treats_empty_success_as_partial_when_another_indexer_fails() {
    let app = test_app().await;
    let empty_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    create_indexer(&app, "Empty Success", "newznab", &empty_url).await;
    create_indexer(&app, "Failing", "newznab", &failing_url).await;

    let response = search(&app, "/api/v1/search?query=no-such-movie").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response_json(response).await, json!([]));
}

#[tokio::test]
async fn changing_indexer_destination_requires_explicit_api_key() {
    let app = test_app().await;
    let created = create_indexer(&app, "Destination", "newznab", "https://one.example/api").await;
    let id = created["id"].as_i64().unwrap();

    let masked_update = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"baseUrl":"https://two.example/api","apiKey":"********"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(masked_update.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(masked_update).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "apiKey"
            && error["errorMessage"] == "Enter the API key again when changing the base URL"
    }));

    let omitted_update = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"baseUrl":"https://two.example/api"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(omitted_update.status(), StatusCode::BAD_REQUEST);

    let explicit_update = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"baseUrl":"https://two.example/api","apiKey":"new-key"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(explicit_update.status(), StatusCode::ACCEPTED);
    assert_eq!(
        response_json(explicit_update).await["baseUrl"],
        "https://two.example/api"
    );
}

#[tokio::test]
async fn stale_indexer_version_is_not_overwritten() {
    use prowlarr_rs::repositories::sqlite::SqliteIndexerRepository;
    use prowlarr_rs::repositories::{IndexerFields, IndexerRepository};

    let pool = db::connect_memory().await.expect("in-memory database");
    let repository: std::sync::Arc<dyn IndexerRepository> =
        std::sync::Arc::new(SqliteIndexerRepository::new(pool));
    let fields = |name: &str, enable: bool| IndexerFields {
        name: name.to_string(),
        implementation: "newznab".to_string(),
        protocol: "usenet".to_string(),
        base_url: "https://indexer.example/api".to_string(),
        api_key: "key".to_string(),
        categories: Vec::new(),
        enable,
        priority: 25,
        app_profile_id: 1,
        tags: Vec::new(),
    };
    let created = repository
        .create(
            fields("Initial", true),
            "now".to_string(),
            "now".to_string(),
            "now".to_string(),
        )
        .await
        .unwrap();
    let updated = repository
        .update(
            created.id,
            fields("Disabled", false),
            created.version,
            "later".to_string(),
        )
        .await
        .unwrap()
        .expect("first update succeeds");
    assert_eq!(updated.version, created.version + 1);
    assert!(!updated.enable);

    let stale = repository
        .update(
            created.id,
            fields("Stale", true),
            created.version,
            "stale".to_string(),
        )
        .await
        .unwrap();
    assert!(stale.is_none());
    let current = repository.get(created.id).await.unwrap().unwrap();
    assert!(!current.enable);
    assert_eq!(current.name, "Disabled");
}

#[tokio::test]
async fn search_restricts_redirects_to_the_same_origin() {
    let app = test_app().await;
    let target_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let hostile_url = start_mock(Router::new().route(
        "/api",
        get(move || {
            let target = format!("{target_url}?t=search&q=matrix");
            async move { (StatusCode::FOUND, [(header::LOCATION, target)], "").into_response() }
        }),
    ))
    .await;
    create_indexer(&app, "Redirecting", "newznab", &hostile_url).await;

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn search_rejects_oversized_responses_before_buffering_all() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::body::Body;
    use axum::extract::State;
    use futures_util::stream;

    async fn oversized_stream(State(yielded): State<Arc<AtomicUsize>>) -> Response {
        let stream = stream::iter((0..512).map(move |_| {
            yielded.fetch_add(65_536, Ordering::SeqCst);
            Ok::<Vec<u8>, std::io::Error>(vec![b'x'; 65_536])
        }));
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/xml")
            .body(Body::from_stream(stream))
            .unwrap()
    }

    let yielded = Arc::new(AtomicUsize::new(0));
    let app = test_app().await;
    let oversized_url = start_mock(
        Router::new()
            .route("/api", get(oversized_stream))
            .with_state(yielded.clone()),
    )
    .await;
    create_indexer(&app, "Oversized", "newznab", &oversized_url).await;

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = response_json(response).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("indexer response exceeds")
    );
    let bytes_read = yielded.load(Ordering::SeqCst);
    assert!(
        bytes_read >= 16 * 1024 * 1024,
        "the request must reach the boundary, read {bytes_read}"
    );
    assert!(
        bytes_read < 24 * 1024 * 1024,
        "the whole 32 MiB body was buffered, read {bytes_read}"
    );
}

#[tokio::test]
async fn auth_setup_login_and_protected_routes() {
    let app = test_app().await;

    let status_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status_response.status(), StatusCode::OK);
    assert_eq!(response_json(status_response).await["setupRequired"], true);

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/indexer")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let setup_response = app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/setup")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"username":"admin","password":"correct horse"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(setup_response.status(), StatusCode::CREATED);
    let cookie = setup_response
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let setup = response_json(setup_response).await;
    assert_eq!(setup["username"], "admin");

    let me_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me_response.status(), StatusCode::OK);
    assert_eq!(response_json(me_response).await["username"], "admin");

    let indexer_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/indexer")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(indexer_response.status(), StatusCode::OK);

    let login_response = app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"username":"admin","password":"correct horse"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_response.status(), StatusCode::OK);

    let logout_response = app
        .clone()
        .oneshot(
            Request::post("/api/v1/auth/logout")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_response.status(), StatusCode::NO_CONTENT);

    let after_logout = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);

    let api_key_response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/indexer")
                .header("x-api-key", API_KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_key_response.status(), StatusCode::OK);
}

async fn start_mock_root(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock application");
    let address = listener.local_addr().expect("mock address");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

async fn application_status_mock(headers: axum::http::HeaderMap) -> Response {
    if headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        != Some("app-key")
    {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    axum::Json(json!({
        "appName": "Radarr",
        "version": "5.0.0"
    }))
    .into_response()
}

async fn lidarr_status_mock(headers: axum::http::HeaderMap) -> Response {
    if headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        != Some("app-key")
    {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    axum::Json(json!({
        "appName": "Lidarr",
        "version": "2.0.0"
    }))
    .into_response()
}

async fn readarr_clone_status_mock(headers: axum::http::HeaderMap) -> Response {
    if headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        != Some("app-key")
    {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    axum::Json(json!({
        "appName": "readarr-rs",
        "version": "0.1.0"
    }))
    .into_response()
}

async fn application_status_missing_version_mock(headers: axum::http::HeaderMap) -> Response {
    if headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        != Some("app-key")
    {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    axum::Json(json!({
        "appName": "Radarr"
    }))
    .into_response()
}

#[tokio::test]
async fn application_crud_masks_secrets_and_validates_profiles() {
    let app = test_app().await;

    let masked_create = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Main",
                        "implementation": "radarr",
                        "baseUrl": "http://radarr.example:7878/",
                        "apiKey": "********",
                        "prowlarrUrl": "http://prowlarr.example:9696/"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(masked_create.status(), StatusCode::BAD_REQUEST);
    let masked_errors = response_json(masked_create).await;
    assert!(masked_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "apiKey"
            && error["errorMessage"] == "Enter the API key; the masked value cannot be used"
    }));

    let create_response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Main",
                        "implementation": "radarr",
                        "baseUrl": "http://radarr.example:7878/",
                        "apiKey": "secret-key",
                        "prowlarrUrl": "http://prowlarr.example:9696/",
                        "syncLevel": "fullSync",
                        "syncCategories": [5000, 2000, 2000],
                        "tags": [3, 1, 1]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_response.status(), StatusCode::CREATED);
    let location = create_response
        .headers()
        .get(header::LOCATION)
        .expect("location header")
        .to_str()
        .unwrap()
        .to_string();
    let application = response_json(create_response).await;
    assert_eq!(application["name"], "Radarr Main");
    assert_eq!(application["implementation"], "Radarr");
    assert_eq!(application["implementationName"], "Radarr");
    assert_eq!(application["configContract"], "RadarrSettings");
    assert_eq!(application["syncLevel"], "fullSync");
    assert_eq!(application["enable"], true);
    assert_eq!(application["tags"], json!([1, 3]));
    assert_eq!(application["fields"][0]["name"], "prowlarrUrl");
    assert_eq!(
        application["fields"][0]["value"],
        "http://prowlarr.example:9696"
    );
    assert_eq!(application["fields"][1]["name"], "baseUrl");
    assert_eq!(
        application["fields"][1]["value"],
        "http://radarr.example:7878"
    );
    assert_eq!(application["fields"][2]["name"], "apiKey");
    assert_eq!(application["fields"][2]["value"], "********");
    assert_eq!(application["fields"][3]["name"], "syncCategories");
    assert_eq!(application["fields"][3]["value"], json!([2000, 5000]));
    assert!(application.get("apiKey").is_none());
    let id = application["id"].as_i64().unwrap();
    assert_eq!(location, format!("/api/v1/applications/{id}"));

    let list_response = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/applications")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_response.status(), StatusCode::OK);
    let listed = response_json(list_response).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], id);

    let duplicate = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "radarr main",
                        "implementation": "radarr",
                        "baseUrl": "http://other.example:7878",
                        "apiKey": "secret-key",
                        "prowlarrUrl": "http://prowlarr.example:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    let duplicate_errors = response_json(duplicate).await;
    assert!(duplicate_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "name"
            && error["errorMessage"] == "An application with this name already exists"
    }));

    let update_without_key = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "syncLevel": "addOnly",
                        "syncCategories": [2010]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(update_without_key.status(), StatusCode::ACCEPTED);
    let updated = response_json(update_without_key).await;
    assert_eq!(updated["name"], "Radarr Main");
    assert_eq!(updated["syncLevel"], "addOnly");
    assert_eq!(updated["fields"][2]["value"], "********");
    assert_eq!(updated["fields"][3]["value"], json!([2010]));

    let destination_without_key = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseUrl": "http://new-radarr.example:7878",
                        "apiKey": "********"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(destination_without_key.status(), StatusCode::BAD_REQUEST);
    let destination_errors = response_json(destination_without_key).await;
    assert!(destination_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "apiKey"
            && error["errorMessage"] == "Enter the API key again when changing the base URL"
    }));

    let destination_with_key = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "baseUrl": "http://new-radarr.example:7878/",
                        "apiKey": "new-secret-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(destination_with_key.status(), StatusCode::ACCEPTED);
    let changed = response_json(destination_with_key).await;
    assert_eq!(
        changed["fields"][1]["value"],
        "http://new-radarr.example:7878"
    );
    assert_eq!(changed["fields"][2]["value"], "********");

    let schema_response = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/applications/schema")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(schema_response.status(), StatusCode::OK);
    let schema = response_json(schema_response).await;
    let schema_array = schema.as_array().unwrap();
    assert_eq!(schema_array.len(), 4);
    assert!(schema_array.iter().any(|entry| {
        entry["implementation"] == "Sonarr" && entry["configContract"] == "SonarrSettings"
    }));

    let invalid_response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "",
                        "implementation": "plex",
                        "baseUrl": "ftp://example.com",
                        "apiKey": "",
                        "prowlarrUrl": "http://user:pass@example.com",
                        "syncLevel": "sometimes",
                        "syncCategories": [-1],
                        "tags": [-5]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_response.status(), StatusCode::BAD_REQUEST);
    let invalid = response_json(invalid_response).await;
    let properties: Vec<&str> = invalid
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|error| error["propertyName"].as_str())
        .collect();
    for expected in [
        "name",
        "implementation",
        "baseUrl",
        "apiKey",
        "prowlarrUrl",
        "syncLevel",
        "syncCategories",
        "tags",
    ] {
        assert!(
            properties.contains(&expected),
            "missing validation for {expected}"
        );
    }

    let delete_response = app
        .clone()
        .oneshot(
            authed(Request::delete(format!("/api/v1/applications/{id}")))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delete_response.status(), StatusCode::OK);
    let missing = app
        .oneshot(
            authed(Request::builder())
                .uri(format!("/api/v1/applications/{id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn application_connection_test_checks_remote_status_endpoint() {
    let mock_base =
        start_mock_root(Router::new().route("/api/v3/system/status", get(application_status_mock)))
            .await;
    let app = test_app().await;

    let success = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Test",
                        "implementation": "Radarr",
                        "baseUrl": mock_base,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(success.status(), StatusCode::OK);
    let result = response_json(success).await;
    assert_eq!(result["valid"], true);
    assert_eq!(result["tested"], true);
    assert_eq!(result["message"], "Connection successful");

    let bad_key = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Test",
                        "implementation": "radarr",
                        "baseUrl": mock_base,
                        "apiKey": "wrong-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_key.status(), StatusCode::BAD_REQUEST);
    let failure = response_json(bad_key).await;
    assert!(failure.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "baseUrl"
            && error["errorMessage"]
                .as_str()
                .is_some_and(|message| message.contains("HTTP 401"))
    }));
}

#[tokio::test]
async fn application_connection_test_reuses_saved_profile_fields() {
    let mock_base =
        start_mock_root(Router::new().route("/api/v3/system/status", get(application_status_mock)))
            .await;
    let app = test_app().await;

    let create = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Saved",
                        "implementation": "Radarr",
                        "baseUrl": mock_base,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create.status(), StatusCode::CREATED);
    let id = response_json(create).await["id"].as_i64().unwrap();

    let saved = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "apiKey": "********"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(saved.status(), StatusCode::OK);
    let result = response_json(saved).await;
    assert_eq!(result["valid"], true);
    assert_eq!(result["tested"], true);

    for blank_key in ["", "   "] {
        let blank = app
            .clone()
            .oneshot(
                authed(Request::post("/api/v1/applications/test"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "id": id,
                            "apiKey": blank_key
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blank.status(), StatusCode::BAD_REQUEST, "{blank_key:?}");
        let blank_errors = response_json(blank).await;
        assert!(blank_errors.as_array().unwrap().iter().any(|error| {
            error["propertyName"] == "apiKey" && error["errorMessage"] == "API key is required"
        }));
    }

    let unsaved = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": 0,
                        "name": "Radarr Unsaved",
                        "implementation": "Radarr",
                        "baseUrl": mock_base,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsaved.status(), StatusCode::OK);

    let negative = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": -1,
                        "apiKey": "********"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(negative.status(), StatusCode::BAD_REQUEST);
    let negative_errors = response_json(negative).await;
    assert!(negative_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "id"
            && error["errorMessage"] == "Application id must not be negative"
    }));

    let moved = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "baseUrl": "http://other.example:7878",
                        "apiKey": "********"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(moved.status(), StatusCode::BAD_REQUEST);
    let moved_errors = response_json(moved).await;
    assert!(moved_errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "apiKey"
            && error["errorMessage"] == "Enter the API key again when changing the base URL"
    }));

    let missing = app
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id + 100,
                        "apiKey": "********"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn application_fields_input_round_trips_with_resource_shape() {
    let app = test_app().await;

    let create = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Sonarr Fields",
                        "implementation": "Sonarr",
                        "syncLevel": "addOnly",
                        "tags": [2, 1],
                        "fields": [
                            {"name": "prowlarrUrl", "value": "http://prowlarr.example:9696/"},
                            {"name": "baseUrl", "value": "http://sonarr.example:8989/"},
                            {"name": "apiKey", "value": "secret-key"},
                            {"name": "syncCategories", "value": [5000, 2000, 2000]},
                            {"name": "ignored", "value": "x"}
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create.status(), StatusCode::CREATED);
    let created = response_json(create).await;
    assert_eq!(
        created["fields"][0]["value"],
        "http://prowlarr.example:9696"
    );
    assert_eq!(created["fields"][1]["value"], "http://sonarr.example:8989");
    assert_eq!(created["fields"][2]["value"], "********");
    assert_eq!(created["fields"][3]["value"], json!([2000, 5000]));
    assert_eq!(created["tags"], json!([1, 2]));
    let id = created["id"].as_i64().unwrap();

    let round_trip = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(created.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(round_trip.status(), StatusCode::ACCEPTED);
    let round_tripped = response_json(round_trip).await;
    assert_eq!(
        round_tripped["fields"][1]["value"],
        "http://sonarr.example:8989"
    );
    assert_eq!(round_tripped["fields"][3]["value"], json!([2000, 5000]));

    let mut moved = created.clone();
    moved["fields"][1]["value"] = json!("http://new-sonarr.example:8989");
    let without_key = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(moved.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(without_key.status(), StatusCode::BAD_REQUEST);

    moved["fields"][2]["value"] = json!("new-key");
    let with_key = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(moved.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(with_key.status(), StatusCode::ACCEPTED);
    let changed = response_json(with_key).await;
    assert_eq!(
        changed["fields"][1]["value"],
        "http://new-sonarr.example:8989"
    );
    assert_eq!(changed["fields"][2]["value"], "********");

    let invalid_fields = app
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Bad Fields",
                        "implementation": "Sonarr",
                        "fields": [
                            {"name": "prowlarrUrl", "value": "http://prowlarr.example:9696"},
                            {"name": "baseUrl", "value": "http://sonarr.example:8989"},
                            {"name": "apiKey", "value": "secret-key"},
                            {"name": "syncCategories", "value": ["bad"]}
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_fields.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(invalid_fields).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "syncCategories"
            && error["errorMessage"] == "syncCategories must be an array of integers"
    }));
}

#[tokio::test]
async fn application_connection_test_checks_remote_identity() {
    let radarr_mock =
        start_mock_root(Router::new().route("/api/v3/system/status", get(application_status_mock)))
            .await;
    let lidarr_mock =
        start_mock_root(Router::new().route("/api/v1/system/status", get(lidarr_status_mock)))
            .await;
    let readarr_clone_mock = start_mock_root(
        Router::new().route("/api/v1/system/status", get(readarr_clone_status_mock)),
    )
    .await;
    let missing_version_mock = start_mock_root(Router::new().route(
        "/api/v3/system/status",
        get(application_status_missing_version_mock),
    ))
    .await;
    let app = test_app().await;

    let mismatch = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Sonarr Test",
                        "implementation": "Sonarr",
                        "baseUrl": radarr_mock,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(mismatch).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "baseUrl"
            && error["errorMessage"]
                .as_str()
                .is_some_and(|message| message.contains("different application"))
    }));

    let lidarr = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Lidarr Test",
                        "implementation": "Lidarr",
                        "baseUrl": lidarr_mock,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lidarr.status(), StatusCode::OK);

    let readarr_clone = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Readarr Clone Test",
                        "implementation": "Readarr",
                        "baseUrl": readarr_clone_mock,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(readarr_clone.status(), StatusCode::OK);

    let missing_version = app
        .oneshot(
            authed(Request::post("/api/v1/applications/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Radarr Missing Version",
                        "implementation": "Radarr",
                        "baseUrl": missing_version_mock,
                        "apiKey": "app-key",
                        "prowlarrUrl": "http://localhost:9696"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_version.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(missing_version).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "baseUrl"
            && error["errorMessage"]
                .as_str()
                .is_some_and(|message| message.contains("missing version"))
    }));
}

#[tokio::test]
async fn application_update_rejects_duplicate_name() {
    let app = test_app().await;
    let create = |name: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(
                authed(Request::post("/api/v1/applications"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "name": name,
                            "implementation": "Radarr",
                            "baseUrl": "http://radarr.example:7878",
                            "apiKey": "secret-key",
                            "prowlarrUrl": "http://prowlarr.example:9696"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
        }
    };
    let first = create("First App").await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first_id = response_json(first).await["id"].as_i64().unwrap();
    let second = create("Second App").await;
    assert_eq!(second.status(), StatusCode::CREATED);

    let duplicate = app
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{first_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"second app"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(duplicate).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "name"
            && error["errorMessage"] == "An application with this name already exists"
    }));
}

#[tokio::test]
async fn stale_application_version_is_not_overwritten() {
    use prowlarr_rs::repositories::sqlite::SqliteApplicationRepository;
    use prowlarr_rs::repositories::{ApplicationFields, ApplicationRepository};

    let pool = db::connect_memory().await.expect("in-memory database");
    let repository: std::sync::Arc<dyn ApplicationRepository> =
        std::sync::Arc::new(SqliteApplicationRepository::new(pool));
    let fields = |name: &str, sync_level: &str| ApplicationFields {
        name: name.to_string(),
        implementation: "Radarr".to_string(),
        base_url: "http://radarr.example:7878".to_string(),
        api_key: "secret-key".to_string(),
        prowlarr_url: "http://prowlarr.example:9696".to_string(),
        sync_level: sync_level.to_string(),
        sync_categories: vec![2000],
        tags: Vec::new(),
    };
    let created = repository
        .create(
            fields("Initial", "disabled"),
            "now".to_string(),
            "now".to_string(),
            "now".to_string(),
        )
        .await
        .unwrap();
    let updated = repository
        .update(
            created.id,
            fields("Updated", "fullSync"),
            created.version,
            "later".to_string(),
        )
        .await
        .unwrap()
        .expect("first update succeeds");
    assert_eq!(updated.version, created.version + 1);
    assert_eq!(updated.sync_level, "fullSync");

    let stale = repository
        .update(
            created.id,
            fields("Stale", "addOnly"),
            created.version,
            "stale".to_string(),
        )
        .await
        .unwrap();
    assert!(stale.is_none());
    let stored = repository
        .get(created.id)
        .await
        .unwrap()
        .expect("stored application");
    assert_eq!(stored.name, "Updated");
    assert_eq!(stored.sync_level, "fullSync");
}

#[derive(Clone)]
struct SyncRemoteState {
    inner: Arc<Mutex<SyncRemoteInner>>,
}

struct SyncRemoteInner {
    indexers: Vec<Value>,
    next_id: i64,
    reject_next_create: bool,
    fail_create_name: Option<String>,
    force_retry_seen: bool,
    writes: Vec<String>,
}

impl SyncRemoteState {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SyncRemoteInner {
                indexers: Vec::new(),
                next_id: 41,
                reject_next_create: false,
                fail_create_name: None,
                force_retry_seen: false,
                writes: Vec::new(),
            })),
        }
    }
}

fn check_remote_key(headers: &axum::http::HeaderMap) -> Option<Response> {
    if headers
        .get("x-api-key")
        .and_then(|value| value.to_str().ok())
        != Some("app-key")
    {
        return Some((StatusCode::UNAUTHORIZED, "unauthorized").into_response());
    }
    None
}

fn mask_indexer_api_key(mut indexer: Value) -> Value {
    if let Some(fields) = indexer.get_mut("fields").and_then(Value::as_array_mut) {
        for field in fields {
            if field.get("name").and_then(Value::as_str) == Some("apiKey")
                && let Some(object) = field.as_object_mut()
            {
                object.insert("value".to_string(), json!("********"));
            }
        }
    }
    indexer
}

async fn sync_remote_list(
    State(state): State<SyncRemoteState>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Some(response) = check_remote_key(&headers) {
        return response;
    }
    let indexers = state.inner.lock().unwrap().indexers.clone();
    axum::Json(indexers).into_response()
}

async fn sync_remote_create(
    State(state): State<SyncRemoteState>,
    headers: axum::http::HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Some(response) = check_remote_key(&headers) {
        return response;
    }
    let mut inner = state.inner.lock().unwrap();
    if inner.fail_create_name.as_deref() == body.get("name").and_then(Value::as_str) {
        return (StatusCode::INTERNAL_SERVER_ERROR, "create failed").into_response();
    }
    let forced = params.get("forceSave").map(String::as_str) == Some("true");
    if inner.reject_next_create && !forced {
        inner.reject_next_create = false;
        return (StatusCode::BAD_REQUEST, "force save required").into_response();
    }
    if forced {
        inner.force_retry_seen = true;
    }
    let id = inner.next_id;
    inner.next_id += 1;
    let mut response_body = body.clone();
    response_body["id"] = json!(id);
    let mut stored = mask_indexer_api_key(body);
    stored["id"] = json!(id);
    inner.indexers.push(stored);
    inner.writes.push(format!("POST {id}"));
    (StatusCode::CREATED, axum::Json(response_body)).into_response()
}

async fn sync_remote_update(
    State(state): State<SyncRemoteState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<i64>,
    Query(params): Query<HashMap<String, String>>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Some(response) = check_remote_key(&headers) {
        return response;
    }
    let mut inner = state.inner.lock().unwrap();
    let forced = params.get("forceSave").map(String::as_str) == Some("true");
    if forced {
        inner.force_retry_seen = true;
    }
    let Some(existing) = inner
        .indexers
        .iter_mut()
        .find(|indexer| indexer["id"].as_i64() == Some(id))
    else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let mut stored = mask_indexer_api_key(body.clone());
    stored["id"] = json!(id);
    *existing = stored;
    inner.writes.push(format!("PUT {id}"));
    let mut response_body = body;
    response_body["id"] = json!(id);
    axum::Json(response_body).into_response()
}

async fn sync_remote_delete(
    State(state): State<SyncRemoteState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Some(response) = check_remote_key(&headers) {
        return response;
    }
    let mut inner = state.inner.lock().unwrap();
    let before = inner.indexers.len();
    inner
        .indexers
        .retain(|indexer| indexer["id"].as_i64() != Some(id));
    if inner.indexers.len() == before {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    inner.writes.push(format!("DELETE {id}"));
    StatusCode::NO_CONTENT.into_response()
}

async fn start_sync_remote() -> (String, SyncRemoteState) {
    let state = SyncRemoteState::new();
    let remote = Router::new()
        .route(
            "/api/v3/indexer",
            get(sync_remote_list).post(sync_remote_create),
        )
        .route(
            "/api/v3/indexer/{id}",
            put(sync_remote_update).delete(sync_remote_delete),
        )
        .with_state(state.clone());
    let base = start_mock_root(remote).await;
    (base, state)
}

async fn create_full_indexer(app: &Router, body: Value) -> Value {
    let response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    response_json(response).await
}

async fn create_full_application(app: &Router, body: Value) -> Value {
    let response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/applications"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    response_json(response).await
}

async fn run_application_sync(app: &Router, body: Option<Value>) -> Response {
    let builder = authed(Request::post("/api/v1/applications/sync"));
    let builder = if body.is_some() {
        builder.header(header::CONTENT_TYPE, "application/json")
    } else {
        builder
    };
    app.clone()
        .oneshot(
            builder
                .body(
                    body.map(|value| Body::from(value.to_string()))
                        .unwrap_or_else(Body::empty),
                )
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn newznab_proxy_serves_caps_search_and_requires_api_key() {
    let app = test_app().await;
    let upstream = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "Proxy Newznab",
            "implementation": "newznab",
            "baseUrl": upstream,
            "apiKey": "secret-key",
            "categories": [2000, 2040, 5000]
        }),
    )
    .await;
    let id = indexer["id"].as_i64().unwrap();

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=caps&apikey=wrong"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
    assert!(response_text(unauthorized).await.contains("code=\"100\""));

    let caps = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=caps&apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(caps.status(), StatusCode::OK);
    assert_eq!(
        caps.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/xml; charset=utf-8"
    );
    let caps_body = response_text(caps).await;
    assert!(caps_body.contains("<category id=\"2000\" name=\"Movies\">"));
    assert!(caps_body.contains("<subcat id=\"2040\""));

    let alias = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/indexer/{id}/newznab?t=caps&apikey={API_KEY}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(alias.status(), StatusCode::OK);

    let search = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/{id}/api?t=search&q=matrix&cat=2000&limit=10&apikey={API_KEY}"
                ))
                .header(header::HOST, "prowlarr.test:9696")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search.status(), StatusCode::OK);
    let search_body = response_text(search).await;
    assert!(search_body.contains("<rss version=\"2.0\""));
    assert!(search_body.contains("<title>The Matrix &amp; Reloaded</title>"));
    assert!(search_body.contains("newznab:attr name=\"category\" value=\"2040\""));
    assert!(search_body.contains(&format!(
        "http://prowlarr.test:9696/{id}/download?link=https%3A%2F%2Findexer.example%2Fnzb%2F1&amp;apikey={API_KEY}"
    )));
    assert!(!search_body.contains("\"https://indexer.example/nzb/1\""));

    let header_auth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=caps"))
                .header("x-api-key", API_KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(header_auth.status(), StatusCode::OK);

    let missing_t = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_t.status(), StatusCode::BAD_REQUEST);
    assert!(response_text(missing_t).await.contains("code=\"200\""));

    let bad_t = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=bogus&apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_t.status(), StatusCode::BAD_REQUEST);
    assert!(response_text(bad_t).await.contains("code=\"202\""));

    let disable = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"enable":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disable.status(), StatusCode::ACCEPTED);

    let disabled = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=caps&apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled.status(), StatusCode::GONE);
    assert!(
        response_text(disabled)
            .await
            .contains("Indexer is disabled")
    );
}

async fn queryless_newznab_mock(Query(params): Query<HashMap<String, String>>) -> Response {
    if params.get("t").map(String::as_str) == Some("search")
        && !params.contains_key("q")
        && params.get("cat").map(String::as_str) == Some("2040")
    {
        xml_response(StatusCode::OK, NEWZNAB_RSS)
    } else {
        (StatusCode::BAD_REQUEST, "unexpected queryless request").into_response()
    }
}

#[tokio::test]
async fn proxy_accepts_queryless_recent_feed_requests() {
    let app = test_app().await;
    let upstream = start_mock(Router::new().route("/api", get(queryless_newznab_mock))).await;
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "Recent Feed",
            "implementation": "newznab",
            "baseUrl": upstream,
            "apiKey": "secret-key",
            "categories": [2000, 2040]
        }),
    )
    .await;
    let id = indexer["id"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/{id}/api?t=tvsearch&cat=2040&limit=25&apikey={API_KEY}"
                ))
                .header(header::HOST, "prowlarr.test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_text(response).await;
    assert!(body.contains("<title>The Matrix &amp; Reloaded</title>"));

    let missing_query = authed(Request::get("/api/v1/search"))
        .body(Body::empty())
        .unwrap();
    let interactive = app.clone().oneshot(missing_query).await.unwrap();
    assert_eq!(interactive.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn proxy_uses_configured_external_url_prefix_for_download_links() {
    let app = test_app_with_external_url(Some("https://public.example/prowlarr/")).await;
    let upstream = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "Prefixed Proxy",
            "implementation": "newznab",
            "baseUrl": upstream,
            "apiKey": "secret-key",
            "categories": [2000]
        }),
    )
    .await;
    let id = indexer["id"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=matrix&apikey={API_KEY}"))
                .header(header::HOST, "internal-backend:9696")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_text(response).await;
    assert!(body.contains(&format!(
        "https://public.example/prowlarr/{id}/download?link="
    )));
    assert!(!body.contains("internal-backend"));
}

async fn response_text(response: Response) -> String {
    String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .expect("response body")
            .to_bytes()
            .to_vec(),
    )
    .expect("utf8 body")
}

#[tokio::test]
async fn application_sync_pushes_updates_removes_and_respects_tags() {
    let (remote_base, remote) = start_sync_remote().await;
    {
        remote.inner.lock().unwrap().reject_next_create = true;
    }
    let app = test_app().await;
    let indexer_a = create_full_indexer(
        &app,
        json!({
            "name": "NZB A",
            "implementation": "newznab",
            "baseUrl": "https://indexer-a.example/api",
            "apiKey": "secret-a",
            "categories": [5000, 2000, 2040],
            "tags": [1],
            "priority": 10
        }),
    )
    .await;
    let indexer_b = create_full_indexer(
        &app,
        json!({
            "name": "Tor B",
            "implementation": "torznab",
            "baseUrl": "https://indexer-b.example/api",
            "apiKey": "secret-b",
            "categories": [5030, 5000],
            "tags": [2],
            "priority": 20
        }),
    )
    .await;
    let disabled = create_full_indexer(
        &app,
        json!({
            "name": "Disabled C",
            "implementation": "newznab",
            "baseUrl": "https://indexer-c.example/api",
            "apiKey": "secret-c",
            "categories": [2000],
            "enable": false
        }),
    )
    .await;
    let id_a = indexer_a["id"].as_i64().unwrap();
    let id_b = indexer_b["id"].as_i64().unwrap();
    assert_eq!(disabled["enable"], false);
    assert_eq!(indexer_a["tags"], json!([1]));
    assert_eq!(indexer_b["categories"], json!([5000, 5030]));

    let application = create_full_application(
        &app,
        json!({
            "name": "Radarr Sync",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync",
            "syncCategories": [2000, 5000]
        }),
    )
    .await;
    let app_id = application["id"].as_i64().unwrap();

    let first = run_application_sync(&app, Some(json!({"forceSync": false}))).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = response_json(first).await;
    assert_eq!(first_body["failed"], 0);
    assert_eq!(first_body["added"], 2);
    assert_eq!(first_body["updated"], 0);
    assert_eq!(first_body["skipped"], 1);
    assert_eq!(first_body["applications"][0]["status"], "ok");
    assert_eq!(first_body["applications"][0]["added"], 2);

    {
        let inner = remote.inner.lock().unwrap();
        assert!(inner.force_retry_seen);
        assert_eq!(inner.indexers.len(), 2);
        let a = inner
            .indexers
            .iter()
            .find(|indexer| indexer["name"] == "NZB A (Prowlarr)")
            .expect("remote A");
        assert_eq!(a["implementation"], "Newznab");
        assert_eq!(a["configContract"], "NewznabSettings");
        assert_eq!(a["priority"], 10);
        assert_eq!(a["fields"][0]["name"], "baseUrl");
        assert_eq!(
            a["fields"][0]["value"],
            format!("http://localhost:9696/{id_a}/")
        );
        let field = |indexer: &Value, name: &str| {
            indexer["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|field| field["name"] == name)
                .map(|field| field["value"].clone())
                .unwrap()
        };
        assert_eq!(field(a, "apiPath"), json!("/api"));
        assert_eq!(field(a, "categories"), json!([2000, 2040, 5000]));
        let b = inner
            .indexers
            .iter()
            .find(|indexer| indexer["name"] == "Tor B (Prowlarr)")
            .expect("remote B");
        assert_eq!(b["implementation"], "Torznab");
        assert_eq!(field(b, "categories"), json!([5000, 5030]));
        assert_eq!(
            field(b, "baseUrl"),
            json!(format!("http://localhost:9696/{id_b}/"))
        );
    }
    let writes_after_first = remote.inner.lock().unwrap().writes.len();

    let second = run_application_sync(&app, None).await;
    assert_eq!(second.status(), StatusCode::OK);
    let second_body = response_json(second).await;
    assert_eq!(second_body["added"], 0);
    assert_eq!(second_body["updated"], 0);
    assert_eq!(second_body["removed"], 0);
    assert_eq!(
        remote.inner.lock().unwrap().writes.len(),
        writes_after_first,
        "unchanged sync must not rewrite remote indexers"
    );

    let priority_update = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id_a}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"priority":15}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(priority_update.status(), StatusCode::ACCEPTED);
    let updated = run_application_sync(&app, None).await;
    let updated_body = response_json(updated).await;
    assert_eq!(updated_body["updated"], 1);
    assert_eq!(updated_body["added"], 0);
    assert_eq!(
        remote
            .inner
            .lock()
            .unwrap()
            .indexers
            .iter()
            .find(|indexer| indexer["name"] == "NZB A (Prowlarr)")
            .unwrap()["priority"],
        15
    );

    let add_only = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"syncLevel":"addOnly"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(add_only.status(), StatusCode::ACCEPTED);
    let priority_again = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/indexer/{id_a}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"priority":17}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(priority_again.status(), StatusCode::ACCEPTED);
    let add_only_sync = run_application_sync(&app, None).await;
    let add_only_body = response_json(add_only_sync).await;
    assert_eq!(add_only_body["updated"], 0);
    assert_eq!(
        remote
            .inner
            .lock()
            .unwrap()
            .indexers
            .iter()
            .find(|indexer| indexer["name"] == "NZB A (Prowlarr)")
            .unwrap()["priority"],
        15,
        "addOnly applications do not update existing remote indexers"
    );

    let full_with_tags = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"syncLevel":"fullSync","tags":[99]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(full_with_tags.status(), StatusCode::ACCEPTED);
    let remove_all = run_application_sync(&app, Some(json!({"forceSync": true}))).await;
    let remove_all_body = response_json(remove_all).await;
    assert_eq!(remove_all_body["removed"], 2);
    assert!(remote.inner.lock().unwrap().indexers.is_empty());

    let tag_match = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"tags":[1]}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tag_match.status(), StatusCode::ACCEPTED);
    let tag_sync = run_application_sync(&app, None).await;
    let tag_body = response_json(tag_sync).await;
    assert_eq!(tag_body["added"], 1);
    assert_eq!(tag_body["skipped"], 0);
    let remainder = remote.inner.lock().unwrap().indexers.clone();
    assert_eq!(remainder.len(), 1);
    assert_eq!(remainder[0]["name"], "NZB A (Prowlarr)");
    assert_eq!(remainder[0]["priority"], 17);

    let add_only_again = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"syncLevel":"addOnly"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(add_only_again.status(), StatusCode::ACCEPTED);
    let delete_indexer = app
        .clone()
        .oneshot(
            authed(Request::delete(format!("/api/v1/indexer/{id_a}")))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delete_indexer.status(), StatusCode::OK);
    let add_only_deleted = run_application_sync(&app, None).await;
    let add_only_deleted_body = response_json(add_only_deleted).await;
    assert_eq!(add_only_deleted_body["removed"], 0);
    assert_eq!(remote.inner.lock().unwrap().indexers.len(), 1);

    let full_again = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"syncLevel":"fullSync"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(full_again.status(), StatusCode::ACCEPTED);
    let remove_deleted = run_application_sync(&app, None).await;
    let remove_deleted_body = response_json(remove_deleted).await;
    assert_eq!(remove_deleted_body["removed"], 1);
    assert!(remote.inner.lock().unwrap().indexers.is_empty());
}

#[tokio::test]
async fn application_sync_add_only_readds_missing_remote_indexer() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    create_full_indexer(
        &app,
        json!({
            "name": "NZB Readd",
            "implementation": "newznab",
            "baseUrl": "https://indexer-readd.example/api",
            "apiKey": "secret-readd",
            "categories": [2000],
            "priority": 10
        }),
    )
    .await;
    create_full_application(
        &app,
        json!({
            "name": "Add Only Sonarr",
            "implementation": "Sonarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "addOnly",
            "syncCategories": [2000]
        }),
    )
    .await;

    let first = run_application_sync(&app, None).await;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(response_json(first).await["added"], 1);
    assert_eq!(remote.inner.lock().unwrap().indexers.len(), 1);

    {
        let mut inner = remote.inner.lock().unwrap();
        inner.indexers.clear();
        inner.writes.clear();
    }

    let second = run_application_sync(&app, None).await;
    assert_eq!(second.status(), StatusCode::OK);
    let body = response_json(second).await;
    assert_eq!(body["added"], 1);
    assert_eq!(body["updated"], 0);
    let inner = remote.inner.lock().unwrap();
    assert_eq!(inner.indexers.len(), 1);
    assert_eq!(inner.indexers[0]["name"], "NZB Readd (Prowlarr)");
    assert!(inner.writes.iter().any(|write| write.starts_with("POST ")));
}

#[tokio::test]
async fn application_sync_preserves_progress_when_a_later_indexer_fails() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    for (name, base_url) in [
        ("A First", "https://indexer-first.example/api"),
        ("B Fails", "https://indexer-fails.example/api"),
    ] {
        create_full_indexer(
            &app,
            json!({
                "name": name,
                "implementation": "newznab",
                "baseUrl": base_url,
                "apiKey": "secret-key",
                "categories": [2000],
                "priority": 10
            }),
        )
        .await;
    }
    create_full_application(
        &app,
        json!({
            "name": "Partial Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;
    remote.inner.lock().unwrap().fail_create_name = Some("B Fails (Prowlarr)".to_string());

    let partial = run_application_sync(&app, None).await;
    assert_eq!(partial.status(), StatusCode::OK);
    let body = response_json(partial).await;
    assert_eq!(body["failed"], 1);
    assert_eq!(body["added"], 1);
    assert_eq!(body["applications"][0]["status"], "failed");
    assert_eq!(body["applications"][0]["added"], 1);
    assert_eq!(body["applications"][0]["error"], "remote returned HTTP 500");
    assert_eq!(remote.inner.lock().unwrap().indexers.len(), 1);

    remote.inner.lock().unwrap().fail_create_name = None;
    let resumed = run_application_sync(&app, None).await;
    assert_eq!(resumed.status(), StatusCode::OK);
    let body = response_json(resumed).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 1);
    assert_eq!(body["updated"], 0);
    let inner = remote.inner.lock().unwrap();
    assert_eq!(inner.indexers.len(), 2);
    assert!(
        inner
            .indexers
            .iter()
            .any(|indexer| indexer["name"] == "A First (Prowlarr)")
    );
    assert!(
        inner
            .indexers
            .iter()
            .any(|indexer| indexer["name"] == "B Fails (Prowlarr)")
    );
}

#[tokio::test]
async fn application_sync_reconciles_mappings_after_remote_reset() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    for (name, base_url) in [
        ("A First", "https://indexer-first.example/api"),
        ("B Second", "https://indexer-second.example/api"),
    ] {
        create_full_indexer(
            &app,
            json!({
                "name": name,
                "implementation": "newznab",
                "baseUrl": base_url,
                "apiKey": "secret-key",
                "categories": [2000],
                "priority": 10
            }),
        )
        .await;
    }
    create_full_application(
        &app,
        json!({
            "name": "Reset Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;

    let first = run_application_sync(&app, None).await;
    assert_eq!(response_json(first).await["added"], 2);
    assert_eq!(remote.inner.lock().unwrap().indexers.len(), 2);

    {
        let mut inner = remote.inner.lock().unwrap();
        inner.indexers.clear();
        inner.next_id = 41;
        inner.writes.clear();
    }

    let after_reset = run_application_sync(&app, None).await;
    assert_eq!(after_reset.status(), StatusCode::OK);
    let body = response_json(after_reset).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 2);
    assert_eq!(body["updated"], 0);
    assert_eq!(remote.inner.lock().unwrap().indexers.len(), 2);

    let steady = run_application_sync(&app, None).await;
    let body = response_json(steady).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 0);
    assert_eq!(body["updated"], 0);
}

fn unrelated_remote_indexer(id: i64) -> Value {
    json!({
        "id": id,
        "name": "Unrelated Indexer",
        "implementation": "Newznab",
        "configContract": "NewznabSettings",
        "enableRss": true,
        "enableAutomaticSearch": true,
        "enableInteractiveSearch": true,
        "priority": 5,
        "tags": [],
        "fields": [
            {"order": 0, "name": "baseUrl", "value": "https://unrelated.example/api"},
            {"order": 1, "name": "apiPath", "value": "/api"},
            {"order": 2, "name": "apiKey", "value": "********"},
            {"order": 3, "name": "categories", "value": [5000]}
        ]
    })
}

#[tokio::test]
async fn application_sync_does_not_reuse_mappings_on_a_new_destination() {
    let (remote_a, remote_a_state) = start_sync_remote().await;
    let (remote_b, remote_b_state) = start_sync_remote().await;
    {
        let mut inner = remote_b_state.inner.lock().unwrap();
        inner.indexers.push(unrelated_remote_indexer(41));
        inner.next_id = 42;
    }
    let app = test_app().await;
    create_full_indexer(
        &app,
        json!({
            "name": "NZB Move",
            "implementation": "newznab",
            "baseUrl": "https://indexer-move.example/api",
            "apiKey": "secret-key",
            "categories": [2000],
            "priority": 10
        }),
    )
    .await;
    let application = create_full_application(
        &app,
        json!({
            "name": "Move Radarr",
            "implementation": "radarr",
            "baseUrl": remote_a,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;
    let app_id = application["id"].as_i64().unwrap();

    let first = run_application_sync(&app, None).await;
    assert_eq!(response_json(first).await["added"], 1);
    assert_eq!(remote_a_state.inner.lock().unwrap().indexers.len(), 1);

    let move_app = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"baseUrl":"{remote_b}","apiKey":"app-key"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(move_app.status(), StatusCode::ACCEPTED);

    let second = run_application_sync(&app, None).await;
    assert_eq!(second.status(), StatusCode::OK);
    let body = response_json(second).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 1);
    assert_eq!(body["updated"], 0);
    assert_eq!(body["removed"], 0);
    let inner = remote_b_state.inner.lock().unwrap();
    assert_eq!(inner.indexers.len(), 2);
    let unrelated = inner
        .indexers
        .iter()
        .find(|indexer| indexer["id"] == 41)
        .expect("unrelated indexer preserved");
    assert_eq!(unrelated["name"], "Unrelated Indexer");
    assert_eq!(
        unrelated["fields"][0]["value"],
        "https://unrelated.example/api"
    );
    let created = inner
        .indexers
        .iter()
        .find(|indexer| indexer["name"] == "NZB Move (Prowlarr)")
        .expect("indexer created on new destination");
    assert_eq!(created["id"], 42);
}

#[tokio::test]
async fn application_sync_updates_remote_when_prowlarr_url_changes() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "NZB Rebase",
            "implementation": "newznab",
            "baseUrl": "https://indexer-rebase.example/api",
            "apiKey": "secret-key",
            "categories": [2000],
            "priority": 10
        }),
    )
    .await;
    let indexer_id = indexer["id"].as_i64().unwrap();
    let application = create_full_application(
        &app,
        json!({
            "name": "Rebase Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;
    let app_id = application["id"].as_i64().unwrap();

    let first = run_application_sync(&app, None).await;
    assert_eq!(response_json(first).await["added"], 1);
    {
        let inner = remote.inner.lock().unwrap();
        assert_eq!(inner.indexers.len(), 1);
        assert_eq!(
            inner.indexers[0]["fields"][0]["value"],
            format!("http://localhost:9696/{indexer_id}/")
        );
    }

    let add_only = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"syncLevel":"addOnly","prowlarrUrl":"http://prowlarr-new.example:9696"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(add_only.status(), StatusCode::ACCEPTED);
    let add_only_sync = run_application_sync(&app, None).await;
    let body = response_json(add_only_sync).await;
    assert_eq!(body["added"], 0);
    assert_eq!(body["updated"], 0);
    {
        let inner = remote.inner.lock().unwrap();
        assert_eq!(inner.indexers.len(), 1);
        assert_eq!(
            inner.indexers[0]["fields"][0]["value"],
            format!("http://localhost:9696/{indexer_id}/")
        );
    }

    let full_sync = app
        .clone()
        .oneshot(
            authed(Request::put(format!("/api/v1/applications/{app_id}")))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"syncLevel":"fullSync"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(full_sync.status(), StatusCode::ACCEPTED);
    let updated = run_application_sync(&app, None).await;
    let body = response_json(updated).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 0);
    assert_eq!(body["updated"], 1);
    assert_eq!(body["removed"], 0);
    let writes_after_update = {
        let inner = remote.inner.lock().unwrap();
        assert_eq!(inner.indexers.len(), 1);
        assert_eq!(inner.indexers[0]["id"], 41);
        assert_eq!(
            inner.indexers[0]["fields"][0]["value"],
            format!("http://prowlarr-new.example:9696/{indexer_id}/")
        );
        inner.writes.len()
    };

    let steady = run_application_sync(&app, None).await;
    let body = response_json(steady).await;
    assert_eq!(body["added"], 0);
    assert_eq!(body["updated"], 0);
    assert_eq!(
        remote.inner.lock().unwrap().writes.len(),
        writes_after_update
    );
}

#[tokio::test]
async fn migration_0007_backfills_destination_and_prowlarr_url() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    for sql in [
        include_str!("../migrations/0001_indexers.sql"),
        include_str!("../migrations/0002_auth.sql"),
        include_str!("../migrations/0003_indexer_version.sql"),
        include_str!("../migrations/0004_clear_legacy_indexer_credentials.sql"),
        include_str!("../migrations/0005_applications.sql"),
        include_str!("../migrations/0006_application_sync.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::query(
        "INSERT INTO application
            (name, implementation, base_url, api_key, prowlarr_url, sync_level,
             sync_categories, tags, added, created_at, updated_at)
         VALUES ('Upgrade', 'radarr', 'http://radarr.example:7878', 'key',
                 'http://prowlarr.example:9696', 'fullSync', '[]', '[]',
                 'now', 'now', 'now')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app_indexer_map
            (app_id, indexer_id, remote_indexer_id, remote_indexer_name)
         VALUES (1, 7, 41, 'NZB (Prowlarr)')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../migrations/0007_app_indexer_map_destination.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let row = sqlx::query_as::<_, (String, String)>(
        "SELECT destination, prowlarr_url FROM app_indexer_map WHERE id = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.0, "http://radarr.example:7878");
    assert_eq!(row.1, "http://prowlarr.example:9696");
}

#[tokio::test]
async fn application_sync_replaces_mapping_when_remote_reuses_an_id() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    create_full_indexer(
        &app,
        json!({
            "name": "NZB Reuse",
            "implementation": "newznab",
            "baseUrl": "https://indexer-reuse.example/api",
            "apiKey": "secret-key",
            "categories": [2000],
            "priority": 10
        }),
    )
    .await;
    create_full_application(
        &app,
        json!({
            "name": "Reuse Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;

    let first = run_application_sync(&app, None).await;
    assert_eq!(response_json(first).await["added"], 1);
    {
        let mut inner = remote.inner.lock().unwrap();
        inner.indexers = vec![unrelated_remote_indexer(41)];
        inner.next_id = 42;
        inner.writes.clear();
    }

    let second = run_application_sync(&app, None).await;
    assert_eq!(second.status(), StatusCode::OK);
    let body = response_json(second).await;
    assert_eq!(body["failed"], 0);
    assert_eq!(body["added"], 1);
    assert_eq!(body["updated"], 0);
    assert_eq!(body["removed"], 0);
    let inner = remote.inner.lock().unwrap();
    assert_eq!(inner.indexers.len(), 2);
    let unrelated = inner
        .indexers
        .iter()
        .find(|indexer| indexer["id"] == 41)
        .expect("reused id preserved");
    assert_eq!(unrelated["name"], "Unrelated Indexer");
    assert_eq!(
        unrelated["fields"][0]["value"],
        "https://unrelated.example/api"
    );
    assert!(inner.writes.iter().all(|write| write.starts_with("POST ")));
}

#[tokio::test]
async fn application_sync_adopts_existing_remote_indexers_for_prowlarr_url() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "NZB Adopt",
            "implementation": "newznab",
            "baseUrl": "https://indexer-adopt.example/api",
            "apiKey": "secret-adopt",
            "categories": [2000],
            "priority": 10
        }),
    )
    .await;
    let indexer_id = indexer["id"].as_i64().unwrap();
    {
        let mut inner = remote.inner.lock().unwrap();
        inner.indexers.push(json!({
            "id": 91,
            "name": "NZB Adopt (Prowlarr)",
            "implementation": "Newznab",
            "configContract": "NewznabSettings",
            "enableRss": true,
            "enableAutomaticSearch": true,
            "enableInteractiveSearch": true,
            "priority": 10,
            "tags": [],
            "fields": [
                {"order": 0, "name": "baseUrl", "value": format!("http://localhost:9696/{indexer_id}/")},
                {"order": 1, "name": "apiPath", "value": "/api"},
                {"order": 2, "name": "apiKey", "value": "********"},
                {"order": 3, "name": "categories", "value": [2000]}
            ]
        }));
    }
    create_full_application(
        &app,
        json!({
            "name": "Adopt Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "app-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;

    let first = run_application_sync(&app, None).await;
    assert_eq!(first.status(), StatusCode::OK);
    let first_body = response_json(first).await;
    assert_eq!(first_body["added"], 0);
    assert_eq!(first_body["updated"], 0);
    {
        let inner = remote.inner.lock().unwrap();
        assert_eq!(inner.indexers.len(), 1);
        assert_eq!(inner.indexers[0]["id"], 91);
        assert!(inner.writes.is_empty());
    }

    let delete = app
        .clone()
        .oneshot(
            authed(Request::delete(format!("/api/v1/indexer/{indexer_id}")))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::OK);
    let removed = run_application_sync(&app, None).await;
    let removed_body = response_json(removed).await;
    assert_eq!(removed_body["removed"], 1);
    assert!(remote.inner.lock().unwrap().indexers.is_empty());
}

#[tokio::test]
async fn application_sync_reports_remote_failures() {
    let (remote_base, remote) = start_sync_remote().await;
    let app = test_app().await;
    create_full_indexer(
        &app,
        json!({
            "name": "NZB A",
            "implementation": "newznab",
            "baseUrl": "https://indexer-a.example/api",
            "apiKey": "secret-a",
            "categories": [2000]
        }),
    )
    .await;
    create_full_application(
        &app,
        json!({
            "name": "Bad Key Radarr",
            "implementation": "radarr",
            "baseUrl": remote_base,
            "apiKey": "wrong-key",
            "prowlarrUrl": "http://localhost:9696",
            "syncLevel": "fullSync"
        }),
    )
    .await;

    let response = run_application_sync(&app, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["failed"], 1);
    assert_eq!(body["applications"][0]["status"], "failed");
    assert_eq!(body["applications"][0]["error"], "remote returned HTTP 401");
    assert!(remote.inner.lock().unwrap().indexers.is_empty());
}

async fn same_origin_newznab_mock(
    headers: axum::http::HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    match params.get("t").map(String::as_str) {
        Some("caps") => xml_response(StatusCode::OK, CAPS_XML),
        Some("search") => {
            let host = headers
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("localhost");
            let body = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss version=\"2.0\" \
                 xmlns:newznab=\"http://www.newznab.com/DTD/2010/feeds/attributes/\">\
                 <channel><item><title>Matrix NZB</title><guid>dl-1</guid>\
                 <link>http://{host}/nzb/1</link>\
                 <enclosure url=\"http://{host}/nzb/1\" length=\"9\" type=\"application/x-nzb\"/>\
                 <newznab:attr name=\"category\" value=\"2000\"/>\
                 </item></channel></rss>"
            );
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
                body,
            )
                .into_response()
        }
        _ => (StatusCode::BAD_REQUEST, "unexpected request type").into_response(),
    }
}

async fn proxy_download_mock() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html"),
            (
                header::CONTENT_DISPOSITION,
                "inline; filename=\"evil.html\"",
            ),
        ],
        "nzb-bytes",
    )
        .into_response()
}

async fn proxy_download_huge_mock() -> Response {
    let chunk = vec![b'x'; 1024 * 1024];
    let body = Body::from_stream(futures_util::stream::iter(
        std::iter::repeat_n(chunk, 65).map(Ok::<_, std::io::Error>),
    ));
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/x-nzb")],
        body,
    )
        .into_response()
}

async fn proxy_download_redirect_mock() -> Response {
    (
        StatusCode::FOUND,
        [(header::LOCATION, "https://evil.example/nzb/1")],
        "",
    )
        .into_response()
}

async fn proxy_download_missing_mock() -> Response {
    (StatusCode::NOT_FOUND, "no such release").into_response()
}

#[tokio::test]
async fn proxy_download_fetches_same_origin_and_rejects_foreign_links() {
    let app = test_app().await;
    let upstream = start_mock(
        Router::new()
            .route("/api", get(same_origin_newznab_mock))
            .route("/nzb/1", get(proxy_download_mock))
            .route("/nzb/huge", get(proxy_download_huge_mock))
            .route("/nzb/redirect", get(proxy_download_redirect_mock))
            .route("/nzb/missing", get(proxy_download_missing_mock)),
    )
    .await;
    let origin = upstream.trim_end_matches("/api").to_string();
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "Download Newznab",
            "implementation": "newznab",
            "baseUrl": upstream,
            "apiKey": "secret-key",
            "categories": [2000]
        }),
    )
    .await;
    let id = indexer["id"].as_i64().unwrap();

    let search = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=matrix&apikey={API_KEY}"))
                .header(header::HOST, "prowlarr.test")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(search.status(), StatusCode::OK);
    let search_body = response_text(search).await;
    assert!(search_body.contains(&format!("http://prowlarr.test/{id}/download?link=")));

    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", &format!("{origin}/nzb/1"))
        .append_pair("apikey", API_KEY)
        .finish();
    let download = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download.status(), StatusCode::OK);
    assert_eq!(
        download.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/x-nzb"
    );
    assert_eq!(
        download
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap(),
        format!("attachment; filename=\"prowlarr-{id}.nzb\"")
    );
    assert_eq!(
        download.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(response_text(download).await, "nzb-bytes");

    // A 404 marks the release unavailable (410 Gone) without counting against indexer health.
    let missing = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", &format!("{origin}/nzb/missing"))
        .append_pair("apikey", API_KEY)
        .finish();
    let missing_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{missing}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_response.status(), StatusCode::GONE);
    let missing_text = response_text(missing_response).await;
    assert!(missing_text.contains("code=\"410\""), "{missing_text}");
    assert_eq!(
        response_json(get_authed(&app, "/api/v1/indexerstatus").await).await,
        json!([])
    );

    for path in ["huge", "redirect"] {
        // A failed download records an indexer failure, so each path gets an unblocked indexer.
        let fresh_app = test_app().await;
        let fresh_indexer = create_full_indexer(
            &fresh_app,
            json!({
                "name": "Download Newznab",
                "implementation": "newznab",
                "baseUrl": upstream,
                "apiKey": "secret-key",
                "categories": [2000]
            }),
        )
        .await;
        let fresh_id = fresh_indexer["id"].as_i64().unwrap();
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("link", &format!("{origin}/nzb/{path}"))
            .append_pair("apikey", API_KEY)
            .finish();
        let failure = fresh_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/{fresh_id}/download?{encoded}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(failure.status(), StatusCode::BAD_GATEWAY, "{path}");

        // The failure blocks the indexer for later requests, with a Retry-After header.
        let blocked = fresh_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/{fresh_id}/api?t=caps&apikey={API_KEY}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
        assert!(
            blocked
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .is_some_and(|seconds| (1..=300).contains(&seconds)),
            "{path}"
        );
        assert!(
            response_text(blocked)
                .await
                .contains("Indexer is disabled till")
        );
    }

    let alias = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/indexer/{id}/download?{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(alias.status(), StatusCode::OK);

    let foreign = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", "https://evil.example/nzb/1")
        .append_pair("apikey", API_KEY)
        .finish();
    let foreign_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{foreign}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(foreign_response.status(), StatusCode::BAD_REQUEST);

    let mut credential_url = url::Url::parse(&format!("{origin}/nzb/1")).unwrap();
    credential_url.set_username("user").unwrap();
    credential_url.set_password(Some("pass")).unwrap();
    let credentials = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", credential_url.as_str())
        .append_pair("apikey", API_KEY)
        .finish();
    let credentials_response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{credentials}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(credentials_response.status(), StatusCode::BAD_REQUEST);

    let unauthorized = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/{id}/download?link={}&apikey=wrong",
                    url::form_urlencoded::byte_serialize(format!("{origin}/nzb/1").as_bytes())
                        .collect::<String>()
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
}

async fn retry_after_429_mock() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, "632")],
        "slow down",
    )
        .into_response()
}

async fn get_authed(app: &Router, uri: &str) -> Response {
    app.clone()
        .oneshot(
            authed(Request::builder())
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn indexer_status_and_health_require_auth() {
    let app = test_app().await;

    for uri in ["/api/v1/indexerstatus", "/api/v1/health", "/health"] {
        let anonymous = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        if uri == "/health" {
            assert_eq!(anonymous.status(), StatusCode::OK, "{uri}");
        } else {
            assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
    }

    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    assert_eq!(statuses.status(), StatusCode::OK);
    assert_eq!(response_json(statuses).await, json!([]));

    let health = get_authed(&app, "/api/v1/health").await;
    assert_eq!(health.status(), StatusCode::OK);
    assert_eq!(response_json(health).await, json!([]));
}

#[tokio::test]
async fn failed_search_blocks_indexer_and_reports_status_and_health() {
    let app = test_app().await;
    let working_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    let working = create_indexer(&app, "Working", "newznab", &working_url).await;
    let failing = create_indexer(&app, "Failing", "newznab", &failing_url).await;
    let working_id = working["id"].as_i64().unwrap();
    let failing_id = failing["id"].as_i64().unwrap();

    // One failing indexer does not hide results from the working one; it becomes blocked.
    let first = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(response_json(first).await.as_array().unwrap().len(), 1);

    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    assert_eq!(statuses.status(), StatusCode::OK);
    let rows = response_json(statuses).await;
    let row = rows.as_array().unwrap().first().expect("blocked row");
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(row["indexerId"], failing_id);
    assert!(row["id"].is_i64());
    assert!(row["initialFailure"].is_string());
    assert!(row["mostRecentFailure"].is_string());
    let disabled_till = row["disabledTill"].as_str().expect("disabledTill");
    let deadline = time::OffsetDateTime::parse(
        disabled_till,
        &time::format_description::well_known::Rfc3339,
    )
    .expect("RFC3339 disabledTill");
    let remaining = (deadline - time::OffsetDateTime::now_utc()).whole_seconds();
    assert!((1..=60).contains(&remaining), "remaining {remaining}");

    let health = get_authed(&app, "/api/v1/health").await;
    assert_eq!(health.status(), StatusCode::OK);
    let entries = response_json(health).await;
    let entries = entries.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["source"], "IndexerStatusCheck");
    assert_eq!(entries[0]["type"], "warning");
    assert_eq!(
        entries[0]["message"],
        "Indexers unavailable due to failures: Failing"
    );
    assert!(
        entries[0]["wikiUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://wiki.servarr.com/")
    );

    // The blocked indexer is skipped: only results from the working indexer remain.
    let partial = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(partial.status(), StatusCode::OK);
    let releases = response_json(partial).await;
    let releases = releases.as_array().unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0]["indexerId"], working_id);

    // Selecting only the blocked indexer reports it as unavailable.
    let selected = search(
        &app,
        &format!("/api/v1/search?query=matrix&indexerIds={failing_id}"),
    )
    .await;
    assert_eq!(selected.status(), StatusCode::BAD_REQUEST);
    let body = response_json(selected).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("all selected indexers being unavailable")
    );

    // The proxy answers 429 with the remaining backoff for every request type.
    for request_type in ["caps", "search&q=matrix"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/{failing_id}/api?t={request_type}&apikey={API_KEY}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let retry_after = response
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .expect("Retry-After header");
        assert!(retry_after <= 60, "retry_after {retry_after}");
        let text = response_text(response).await;
        assert!(text.contains("code=\"429\""), "{text}");
        assert!(text.contains("Indexer is disabled till"), "{text}");
    }

    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", &format!("{failing_url}/nzb/1"))
        .append_pair("apikey", API_KEY)
        .finish();
    let download = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{failing_id}/download?{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(download.headers().get(header::RETRY_AFTER).is_some());

    // Deleting the indexer clears its status row.
    let deleted = app
        .clone()
        .oneshot(
            authed(Request::delete(format!("/api/v1/indexer/{failing_id}")))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::OK);
    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    assert_eq!(response_json(statuses).await, json!([]));
    let health = get_authed(&app, "/api/v1/health").await;
    assert_eq!(response_json(health).await, json!([]));
}

#[tokio::test]
async fn rate_limited_search_honors_retry_after_exactly() {
    let app = test_app().await;
    let limited_url = start_mock(Router::new().route("/api", get(retry_after_429_mock))).await;
    let indexer = create_indexer(&app, "Limited", "newznab", &limited_url).await;
    let id = indexer["id"].as_i64().unwrap();

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert!(
        response_json(response).await["message"]
            .as_str()
            .unwrap()
            .contains("indexer returned HTTP 429")
    );

    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    let rows = response_json(statuses).await;
    let row = &rows.as_array().unwrap()[0];
    let deadline = time::OffsetDateTime::parse(
        row["disabledTill"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let remaining = (deadline - time::OffsetDateTime::now_utc()).whole_seconds();
    assert!((620..=632).contains(&remaining), "remaining {remaining}");

    let proxied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=matrix&apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(proxied.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after = proxied
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .expect("Retry-After header");
    assert!(
        (620..=632).contains(&retry_after),
        "retry_after {retry_after}"
    );
}

#[tokio::test]
async fn all_failing_indexers_report_a_health_error() {
    let app = test_app().await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    create_indexer(&app, "Failing Only", "newznab", &failing_url).await;

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);

    let health = get_authed(&app, "/api/v1/health").await;
    let entries = response_json(health).await;
    let entries = entries.as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["source"], "IndexerStatusCheck");
    assert_eq!(entries[0]["type"], "error");
    assert_eq!(
        entries[0]["message"],
        "All indexers are unavailable due to failures"
    );
}

#[tokio::test]
async fn proxy_download_rate_limit_records_backoff_and_returns_429() {
    let app = test_app().await;
    let upstream = start_mock(
        Router::new()
            .route("/api", get(same_origin_newznab_mock))
            .route("/nzb/limited", get(retry_after_429_mock)),
    )
    .await;
    let origin = upstream.trim_end_matches("/api").to_string();
    let indexer = create_full_indexer(
        &app,
        json!({
            "name": "Limited Download",
            "implementation": "newznab",
            "baseUrl": upstream,
            "apiKey": "secret-key",
            "categories": [2000]
        }),
    )
    .await;
    let id = indexer["id"].as_i64().unwrap();

    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", &format!("{origin}/nzb/limited"))
        .append_pair("apikey", API_KEY)
        .finish();
    let download = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(download.headers().get(header::RETRY_AFTER).unwrap(), "632");
    let text = response_text(download).await;
    assert!(text.contains("code=\"429\""), "{text}");

    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    let rows = response_json(statuses).await;
    let row = &rows.as_array().unwrap()[0];
    let deadline = time::OffsetDateTime::parse(
        row["disabledTill"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let remaining = (deadline - time::OffsetDateTime::now_utc()).whole_seconds();
    assert!((620..=632).contains(&remaining), "remaining {remaining}");
}

async fn zero_retry_after_mock() -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, "0")],
        "slow down",
    )
        .into_response()
}

#[tokio::test]
async fn retry_after_zero_records_no_block() {
    let app = test_app().await;
    let upstream = start_mock(
        Router::new()
            .route("/api", get(zero_retry_after_mock))
            .route("/nzb/limited", get(zero_retry_after_mock)),
    )
    .await;
    let indexer = create_indexer(&app, "Zero Retry", "newznab", &upstream).await;
    let id = indexer["id"].as_i64().unwrap();

    let response = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        response_json(get_authed(&app, "/api/v1/indexerstatus").await).await,
        json!([])
    );

    // The next request is not blocked.
    let again = search(&app, "/api/v1/search?query=matrix").await;
    assert_eq!(again.status(), StatusCode::BAD_GATEWAY);

    // A proxy search still reports the upstream rate limit as HTTP 429 even though the
    // zero Retry-After left no persisted block deadline.
    let proxied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/api?t=search&q=matrix&apikey={API_KEY}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(proxied.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(proxied.headers().get(header::RETRY_AFTER).is_none());
    let text = response_text(proxied).await;
    assert!(text.contains("code=\"429\""), "{text}");
    assert!(
        response_json(get_authed(&app, "/api/v1/indexerstatus").await)
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );

    let origin = upstream.trim_end_matches("/api").to_string();
    let encoded = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("link", &format!("{origin}/nzb/limited"))
        .append_pair("apikey", API_KEY)
        .finish();
    let download = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{id}/download?{encoded}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(download.headers().get(header::RETRY_AFTER).is_none());
    assert!(
        response_json(get_authed(&app, "/api/v1/indexerstatus").await)
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn draft_indexer_test_does_not_touch_saved_status() {
    let app = test_app().await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    let indexer = create_indexer(&app, "Saved Draft", "newznab", &failing_url).await;
    let id = indexer["id"].as_i64().unwrap();

    // A matching saved test records a failure.
    let matching = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "name": "Saved Draft",
                        "implementation": "newznab",
                        "baseUrl": failing_url,
                        "apiKey": "secret-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(matching.status(), StatusCode::BAD_REQUEST);
    let rows = response_json(get_authed(&app, "/api/v1/indexerstatus").await).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    let deadline_before = rows[0]["disabledTill"].clone();

    // A draft with a different API key reusing the saved id changes nothing.
    let draft = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "name": "Saved Draft",
                        "implementation": "newznab",
                        "baseUrl": failing_url,
                        "apiKey": "other-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(draft.status(), StatusCode::BAD_REQUEST);
    let rows = response_json(get_authed(&app, "/api/v1/indexerstatus").await).await;
    assert_eq!(rows[0]["disabledTill"], deadline_before);

    // A successful draft against another endpoint does not clear the saved block.
    let working_url = start_mock(Router::new().route("/api", get(newznab_mock))).await;
    let other = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "name": "Saved Draft",
                        "implementation": "newznab",
                        "baseUrl": working_url,
                        "apiKey": "secret-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::OK);
    let rows = response_json(get_authed(&app, "/api/v1/indexerstatus").await).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["disabledTill"], deadline_before);
}

#[tokio::test]
async fn saved_indexer_test_failure_records_status() {
    let app = test_app().await;
    let failing_url = start_mock(Router::new().route("/api", get(failing_mock))).await;
    let indexer = create_indexer(&app, "Saved", "newznab", &failing_url).await;
    let id = indexer["id"].as_i64().unwrap();

    // Testing a saved indexer against a failing base URL records a failure for that id.
    let failed = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "id": id,
                        "name": "Saved",
                        "implementation": "newznab",
                        "baseUrl": failing_url,
                        "apiKey": "secret-key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(failed.status(), StatusCode::BAD_REQUEST);
    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    let rows = response_json(statuses).await;
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["indexerId"], id);

    // An unsaved test configuration has no id and records nothing.
    let unsaved = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "Unsaved",
                        "implementation": "newznab",
                        "baseUrl": failing_url,
                        "apiKey": "key"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unsaved.status(), StatusCode::BAD_REQUEST);
    let statuses = get_authed(&app, "/api/v1/indexerstatus").await;
    assert_eq!(response_json(statuses).await.as_array().unwrap().len(), 1);
}
