use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use prowlarr_rs::bootstrap;
use prowlarr_rs::build_app;
use prowlarr_rs::db;
use serde_json::Value;
use tower::ServiceExt;

const API_KEY: &str = "test-api-key";

fn authed(builder: axum::http::request::Builder) -> axum::http::request::Builder {
    builder.header("x-api-key", API_KEY)
}

async fn test_app() -> axum::Router {
    let pool = db::connect_memory().await.expect("in-memory database");
    build_app(bootstrap::sqlite_state(pool, Some(API_KEY.to_string()), false).await)
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json response")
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
    assert_eq!(body["migrationVersion"], 2);
    assert_eq!(body["mode"], "console");
    assert_eq!(body["runtimeName"], "rust");
    assert_eq!(body["isLinux"], cfg!(target_os = "linux"));
    assert!(body["startTime"].is_string());
}

#[tokio::test]
async fn indexer_crud_masks_secrets_and_uses_validation_arrays() {
    let app = test_app().await;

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
    assert_eq!(indexer["categories"], serde_json::json!([2000, 5000]));
    assert_eq!(indexer["enable"], true);
    assert_eq!(indexer["priority"], 10);
    assert_eq!(indexer["appProfileId"], 1);
    assert_eq!(indexer["tags"], serde_json::json!([]));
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
    assert_eq!(updated["categories"], serde_json::json!([2000, 5000]));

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
async fn indexer_test_schema_and_search_validation() {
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

    let valid_test = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer/test"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Test","implementation":"torznab","baseUrl":"https://example.test/api","apiKey":"key"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(valid_test.status(), StatusCode::OK);
    assert_eq!(response_json(valid_test).await["valid"], true);

    let empty_search = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/search?query=matrix")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(empty_search.status(), StatusCode::OK);
    assert_eq!(response_json(empty_search).await, serde_json::json!([]));

    let missing_query = app
        .clone()
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/search")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_query.status(), StatusCode::BAD_REQUEST);
    let errors = response_json(missing_query).await;
    assert!(errors.as_array().unwrap().iter().any(|error| {
        error["propertyName"] == "query" && error["errorMessage"] == "Search query is required"
    }));

    // Configure an enabled indexer: search now reports transport not implemented instead of
    // pretending there are no results.
    let create_response = app
        .clone()
        .oneshot(
            authed(Request::post("/api/v1/indexer"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Configured","implementation":"newznab","baseUrl":"https://example.test/api","apiKey":"key"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_response.status(), StatusCode::CREATED);

    let configured_search = app
        .oneshot(
            authed(Request::builder())
                .uri("/api/v1/search?query=matrix")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(configured_search.status(), StatusCode::NOT_IMPLEMENTED);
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
