use ruvel::database::{DB, DatabaseConnection, DatabaseManager};
use ruvel::foundation::Application;
use ruvel::http::Response;
use serde::Serialize;
use sqlx::sqlite::SqlitePoolOptions;
use tokio::net::TcpListener;

#[derive(Serialize)]
struct Message {
    message: &'static str,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args().nth(1).ok_or("expected listen address")?;
    let app = Application::configure(".")
        .with_routing(|routing| {
            routing.using(|route| {
                route.get("/plain", |_| async { Response::ok().text("Hello, World!") });
                route.get("/json", |_| async {
                    Response::ok().json(
                        serde_json::to_string(&Message {
                            message: "Hello, World!",
                        })
                        .expect("serializing a static string"),
                    )
                });
                route.get("/users/{id}", |req| async move {
                    match req.param("id") {
                        Some(id) => Response::ok().text(id),
                        None => Response::bad_request(),
                    }
                });
                route.get("/db", |_| async {
                    let Ok(DatabaseConnection::Sqlite(pool)) = DB::default_connection() else {
                        return Response::from_code(500).unwrap();
                    };
                    match sqlx::query_scalar::<_, i64>("SELECT value FROM items WHERE id = ?")
                        .bind(1_i64)
                        .fetch_one(&pool)
                        .await
                    {
                        Ok(value) => Response::ok().text(value.to_string()),
                        Err(_) => Response::from_code(500).unwrap(),
                    }
                });
            });
        })
        .create();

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
    let db = app.make::<DatabaseManager>()?;
    db.add_connection("benchmark", DatabaseConnection::Sqlite(pool));
    db.set_default_connection("benchmark");

    app.serve(TcpListener::bind(address).await?).await
}
