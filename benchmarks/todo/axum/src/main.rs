//! The same three routes as `benchmarks/todo/server.ts`, in axum.
//!
//! The store is a `Mutex<Vec<Todo>>` rather than anything cleverer, because
//! the TypeScript servers are single-threaded and a lock-free store would be
//! measuring a different program. For the same reason the runtime is given
//! one worker thread: what is being compared is a request through a server,
//! and giving one side every core and the other one is not that comparison.
//!
//! The body is parsed as `serde_json::Value` rather than into a struct, for
//! the reason `benchmarks/json/serde/` gives: `JSON.parse` answers a document
//! whose shape nothing knew, and a `#[derive(Deserialize)]` into a known
//! struct is a different program.

use std::sync::{Arc, Mutex};

use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::Serialize;

#[derive(Clone, Serialize)]
struct Todo {
    id: u64,
    title: String,
    done: bool,
}

struct Store {
    todos: Vec<Todo>,
    next: u64,
}

type Shared = Arc<Mutex<Store>>;

fn json(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn list(State(s): State<Shared>) -> Response {
    let g = s.lock().expect("the store");
    json(StatusCode::OK, serde_json::to_string(&g.todos).expect("a document"))
}

async fn one(State(s): State<Shared>, Path(id): Path<u64>) -> Response {
    let g = s.lock().expect("the store");
    match g.todos.iter().find(|t| t.id == id) {
        Some(t) => json(StatusCode::OK, serde_json::to_string(t).expect("a document")),
        None => json(StatusCode::NOT_FOUND, r#"{"error":"not found"}"#.into()),
    }
}

async fn create(State(s): State<Shared>, body: String) -> Response {
    let parsed: serde_json::Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(_) => return json(StatusCode::BAD_REQUEST, r#"{"error":"title is required"}"#.into()),
    };
    let title = match parsed.get("title").and_then(|v| v.as_str()) {
        Some(t) => t.to_string(),
        None => return json(StatusCode::BAD_REQUEST, r#"{"error":"title is required"}"#.into()),
    };
    let done = parsed.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut g = s.lock().expect("the store");
    let id = g.next;
    g.next += 1;
    let made = Todo { id, title, done };
    g.todos.push(made.clone());
    if g.todos.len() > 200 {
        g.todos.remove(0);
    }
    json(StatusCode::CREATED, serde_json::to_string(&made).expect("a document"))
}

async fn missing() -> Response {
    json(StatusCode::NOT_FOUND, r#"{"error":"not found"}"#.into())
}

fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(0);
    let mut todos = Vec::new();
    let mut next = 1u64;
    for i in 0..20 {
        todos.push(Todo { id: next, title: format!("seeded task {i}"), done: i % 3 == 0 });
        next += 1;
    }
    let state: Shared = Arc::new(Mutex::new(Store { todos, next }));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a runtime");
    rt.block_on(async move {
        let app = Router::new()
            .route("/todos", get(list).post(create))
            .route("/todos/{id}", get(one))
            .fallback(missing)
            .with_state(state);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("a port");
        println!("listening {}", listener.local_addr().expect("an address").port());
        axum::serve(listener, app).await.expect("serving");
    });
}
