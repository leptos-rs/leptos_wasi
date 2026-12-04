use ntex::SharedCfg;
use ntex::web::types::{Json, Path};
use ntex::web::{self, App, HttpResponse, HttpServer};
use serde::Serialize;
use sqlx::sqlite::SqlitePoolOptions;

#[derive(Serialize)]
struct Message {
    message: &'static str,
}

#[ntex::main(name = "parity-benchmark", signals = true)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args().nth(1).ok_or("expected listen address")?;
    let workers: usize = std::env::var("TOKIO_WORKER_THREADS")?.parse()?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::query("CREATE TABLE items (id INTEGER PRIMARY KEY, value INTEGER NOT NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO items VALUES (1, 42)")
        .execute(&pool)
        .await?;

    HttpServer::new(async move |_: &()| {
        let pool = pool.clone();
        App::new()
            .route("/plain", web::get().to(async || "Hello, World!"))
            .route(
                "/json",
                web::get().to(async || {
                    Json(Message {
                        message: "Hello, World!",
                    })
                }),
            )
            .route(
                "/users/{id}",
                web::get().to(async |id: Path<String>| id.into_inner()),
            )
            .route(
                "/db",
                web::get().to(async move || {
                    match sqlx::query_scalar::<_, i64>("SELECT value FROM items WHERE id = ?")
                        .bind(1_i64)
                        .fetch_one(&pool)
                        .await
                    {
                        Ok(value) => HttpResponse::Ok()
                            .content_type("text/plain; charset=utf-8")
                            .body(value.to_string()),
                        Err(_) => HttpResponse::InternalServerError().build(),
                    }
                }),
            )
    })
    .bind(address, SharedCfg::new("parity-benchmark"))?
    .workers(workers)
    .run()
    .await?;
    Ok(())
}
