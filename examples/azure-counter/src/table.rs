//! Azure Table Storage over plain REST.
//!
//! There is no maintained first-party crate for Table Storage: the legacy
//! `azure_data_tables` is community-maintained, deprecated upstream, and
//! carries a production-blocking response-parsing bug, while the official
//! Azure SDK for Rust ships no Tables client at all. The REST surface is
//! small and stable, so this module implements exactly the four operations
//! the counter needs against it - SharedKey signing included - and nothing
//! more. Everything targets the documented service behavior, so the same
//! code runs against azurite locally and real storage accounts in Azure.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// Connection settings parsed out of a standard Azure Storage connection
/// string. azurite's well-known development string works unchanged, which
/// is what the local validation loop uses.
pub struct TableEndpoint {
    pub account: String,
    key: Vec<u8>,
    base: String,
    /// The path portion of the endpoint URL: `/devstoreaccount1` for
    /// path-style endpoints like azurite, empty for host-style cloud
    /// endpoints. It participates in the canonicalized resource, which is
    /// `/{account}` plus the request's full URL path - so path-style
    /// addressing signs the account segment twice, exactly as the service
    /// documents for the emulator.
    base_path: String,
    http: reqwest::Client,
}

impl TableEndpoint {
    pub fn from_connection_string(connection: &str) -> Result<Self, String> {
        let mut account = None;
        let mut key = None;
        let mut table_endpoint = None;
        let mut protocol = "https";
        for part in connection.split(';') {
            let Some((name, value)) = part.split_once('=') else {
                continue;
            };
            match name {
                "AccountName" => account = Some(value.to_owned()),
                "AccountKey" => key = Some(value.to_owned()),
                "TableEndpoint" => table_endpoint = Some(value.trim_end_matches('/').to_owned()),
                "DefaultEndpointsProtocol" => protocol = if value == "http" { "http" } else { "https" },
                _ => {}
            }
        }
        let account = account.ok_or("connection string carries no AccountName")?;
        let key = key.ok_or("connection string carries no AccountKey")?;
        let key = STANDARD
            .decode(&key)
            .map_err(|error| format!("AccountKey is not valid base64: {error}"))?;
        // An explicit TableEndpoint - azurite's is path-style and already
        // carries the account segment - is used verbatim. Without one the
        // string targets the cloud default, which is host-style.
        let base = table_endpoint
            .unwrap_or_else(|| format!("{protocol}://{account}.table.core.windows.net"));
        let base_path = reqwest::Url::parse(&base)
            .map(|url| url.path().trim_end_matches('/').to_owned())
            .unwrap_or_default();
        let base_path = if base_path == "/" { String::new() } else { base_path };
        Ok(Self {
            base,
            account,
            key,
            base_path,
            http: reqwest::Client::new(),
        })
    }

    /// Signs one request per the service's SharedKey scheme: the
    /// string-to-sign is verb, content-md5 (unused here), content-type,
    /// the RFC1123 date, and the canonicalized resource - which for table
    /// operations carrying no `comp` query is `/account` plus the full
    /// URL path. Unlike the blob service, the table service signs the
    /// `x-ms-date` value in the Date element rather than blanking it.
    fn sign(&self, method: &str, resource_path: &str, content_type: &str, date: &str) -> String {
        let string_to_sign = format!(
            "{method}\n\n{content_type}\n{date}\n/{}{}{resource_path}",
            self.account, self.base_path
        );
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.key).expect("hmac keys are free-length");
        mac.update(string_to_sign.as_bytes());
        format!("SharedKey {}:{}", self.account, STANDARD.encode(mac.finalize().into_bytes()))
    }

    /// Issues one signed request. `content_type` participates in the
    /// signature even when the body is empty, so it must match what the
    /// signature covered - for bodyless reads that is the empty string.
    async fn send(
        &self,
        method: reqwest::Method,
        resource_path: &str,
        body: Option<serde_json::Value>,
        extra: &[(&str, &str)],
    ) -> reqwest::Result<reqwest::Response> {
        let date = httpdate::fmt_http_date(std::time::SystemTime::now());
        let content_type = if body.is_some() { "application/json" } else { "" };
        let authorization = self.sign(method.as_str(), resource_path, content_type, &date);
        let url = format!("{}{}", self.base, resource_path);
        let mut request = self
            .http
            .request(method, &url)
            .header("authorization", authorization)
            .header("x-ms-date", &date)
            .header("x-ms-version", "2019-02-02")
            .header("accept", "application/json;odata=nometadata");
        for (name, value) in extra {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .json(&body);
        }
        request.send().await
    }
}

/// Creates the table once at startup. Already-existing is success here:
/// the counter cares that the table exists, not who created it.
pub async fn create_table(endpoint: &TableEndpoint, table: &str) -> Result<(), String> {
    let response = endpoint
        .send(
            reqwest::Method::POST,
            "/Tables",
            Some(serde_json::json!({ "TableName": table })),
            &[("prefer", "return-no-content")],
        )
        .await
        .map_err(|error| error.to_string())?;
    if response.status().is_success() || response.status() == reqwest::StatusCode::CONFLICT {
        Ok(())
    } else {
        Err(format!("table creation failed with {}", response.status()))
    }
}

fn entity_path(table: &str, partition: &str, row: &str) -> String {
    format!("/{table}(PartitionKey='{partition}',RowKey='{row}')")
}

/// Reads the counter entity: the count plus the ETag the optimistic
/// concurrency write will need. A missing entity is `None`, not an error.
pub async fn read(endpoint: &TableEndpoint, table: &str, partition: &str, row: &str) -> Result<Option<(i32, String)>, String> {
    let response = endpoint
        .send(reqwest::Method::GET, &entity_path(table, partition, row), None, &[])
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let etag = response
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("*")
        .to_owned();
    if !response.status().is_success() {
        return Err(format!("table read failed with {}", response.status()));
    }
    let body: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    let count = body.get("cnt").and_then(|value| value.as_i64()).unwrap_or(0) as i32;
    Ok(Some((count, etag)))
}

/// Inserts the counter entity for the first increment. Conflict means a
/// concurrent first increment won the race - the caller retries.
pub async fn insert(endpoint: &TableEndpoint, table: &str, partition: &str, row: &str, count: i32) -> Result<bool, String> {
    let body = serde_json::json!({
        "PartitionKey": partition,
        "RowKey": row,
        "cnt": count,
    });
    let response = endpoint
        .send(
            reqwest::Method::POST,
            &format!("/{table}"),
            Some(body),
            &[("prefer", "return-no-content")],
        )
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == reqwest::StatusCode::CONFLICT {
        return Ok(false);
    }
    if response.status().is_success() {
        Ok(true)
    } else {
        Err(format!("table insert failed with {}", response.status()))
    }
}

/// Writes the incremented count guarded by the ETag read earlier. A 412
/// means the entity moved under us - the caller retries from a fresh read.
pub async fn merge(endpoint: &TableEndpoint, table: &str, partition: &str, row: &str, count: i32, etag: &str) -> Result<bool, String> {
    let response = endpoint
        .send(
            // MERGE is the upsert-shaped partial update verb; with the full
            // property set in the body it behaves as replace here.
            reqwest::Method::from_bytes(b"MERGE").expect("MERGE is a valid method"),
            &entity_path(table, partition, row),
            Some(serde_json::json!({ "cnt": count })),
            &[("if-match", etag)],
        )
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
        return Ok(false);
    }
    if response.status().is_success() {
        Ok(true)
    } else {
        Err(format!("table merge failed with {}", response.status()))
    }
}
