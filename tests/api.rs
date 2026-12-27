use std::collections::HashMap;

use axum::Router;
use axum::body::Body;
use axum::extract::Query;
use axum::http::{Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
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
    let pool = db::connect_memory().await.expect("in-memory database");
    build_app(bootstrap::sqlite_state(pool, Some(API_KEY.to_string()), false).await)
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
    assert_eq!(body["migrationVersion"], 5);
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
