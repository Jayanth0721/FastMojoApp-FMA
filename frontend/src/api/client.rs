//! Typed HTTP client for communicating with the FastAPI backend.

use std::rc::Rc;

use dioxus::prelude::*;
use reqwest::Client;

use crate::api::types::*;

#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    client: Rc<Client>,
}

impl ApiClient {
    pub fn new(base_url: String) -> Self {
        #[cfg(target_arch = "wasm32")]
        let resolved_base = if base_url.trim().is_empty() {
            web_sys::window()
                .and_then(|w| w.location().origin().ok())
                .filter(|origin| !origin.is_empty() && origin != "null")
                .unwrap_or_else(|| "http://127.0.0.1:8000".to_string())
        } else {
            base_url
        };

        #[cfg(not(target_arch = "wasm32"))]
        let resolved_base = base_url;

        Self {
            base_url: resolved_base,
            client: Rc::new(Client::new()),
        }
    }

    pub fn base_url(&self) -> &str {
        if self.base_url.is_empty() {
            "Same origin (/api)"
        } else {
            &self.base_url
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    pub fn media_url(&self, filename: &str) -> String {
        self.url(&format!("/uploads/{}", encode_uri_component(filename)))
    }

    pub fn convert_download_url(&self, filename: &str) -> String {
        self.url(&format!(
            "/api/convert/download/{}",
            encode_uri_component(filename)
        ))
    }

    // ---- System ----

    pub async fn health(&self) -> Result<HealthResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/health"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<HealthResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    // ---- Media ----

    pub async fn list_media(&self) -> Result<MediaListResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/media/list"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<MediaListResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

#[cfg(target_arch = "wasm32")]
async fn wasm_post_form(url: &str, form_data: &web_sys::FormData) -> Result<String, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestInit, RequestMode, Response};

    let window = web_sys::window().ok_or("No browser window available")?;
    let opts = RequestInit::new();
    opts.set_method("POST");
    opts.set_body(form_data);
    opts.set_mode(RequestMode::Cors);

    let request = Request::new_with_str_and_init(url, &opts)
        .map_err(|e| format!("Failed to create request: {e:?}"))?;

    let resp_val = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| format!("Network error: {e:?}"))?;

    let resp: Response = resp_val
        .dyn_into()
        .map_err(|e| format!("Failed to parse response: {e:?}"))?;

    if !resp.ok() {
        return Err(format!("HTTP error: {}", resp.status()));
    }

    let text_val = JsFuture::from(
        resp.text().map_err(|e| format!("Failed reading response text: {e:?}"))?,
    )
    .await
    .map_err(|e| format!("Failed reading text: {e:?}"))?;

    text_val
        .as_string()
        .ok_or_else(|| "Response text was not a string".to_string())
}

    pub async fn upload_media_files(
        &self,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<UploadResponse, String> {
        #[cfg(target_arch = "wasm32")]
        {
            use web_sys::{Blob, FormData};
            let form_data = FormData::new().map_err(|e| format!("FormData error: {e:?}"))?;
            for (name, bytes) in files {
                let u8_array = js_sys::Uint8Array::from(bytes.as_slice());
                let array = js_sys::Array::new();
                array.push(&u8_array);
                let blob = Blob::new_with_u8_array_sequence(&array)
                    .map_err(|e| format!("Blob error: {e:?}"))?;
                form_data
                    .append_with_blob_and_filename("files", &blob, &name)
                    .map_err(|e| format!("Append files error: {e:?}"))?;
            }

            let text = Self::wasm_post_form(&self.url("/api/media/upload"), &form_data).await?;
            serde_json::from_str::<UploadResponse>(&text)
                .map_err(|e| format!("JSON parse error: {e}"))
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut form = reqwest::multipart::Form::new();
            for (name, bytes) in files {
                let part = reqwest::multipart::Part::bytes(bytes).file_name(name);
                form = form.part("files", part);
            }

            let resp = self
                .client
                .post(self.url("/api/media/upload"))
                .multipart(form)
                .send()
                .await
                .map_err(|e| format!("Network error: {e}"))?;

            if !resp.status().is_success() {
                return Err(format!("HTTP error: {}", resp.status()));
            }

            resp.json::<UploadResponse>()
                .await
                .map_err(|e| format!("JSON parse error: {e}"))
        }
    }

    pub async fn delete_media(&self, filename: &str) -> Result<(), String> {
        let resp = self
            .client
            .delete(self.url(&format!(
                "/api/media/delete/{}",
                encode_uri_component(filename)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    pub async fn rename_media(&self, old_name: &str, new_name: &str) -> Result<(), String> {
        let params = [("new_name", new_name)];
        let resp = self
            .client
            .post(self.url(&format!(
                "/api/media/rename/{}",
                encode_uri_component(old_name)
            )))
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    // ---- Converter ----

    pub fn convert_batch_zip_url(&self) -> String {
        self.url("/api/convert/batch-zip")
    }

    pub async fn convert_file_with_options(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        target_format: Option<String>,
        quality: Option<u32>,
        scale: Option<u32>,
        bitrate: Option<String>,
    ) -> Result<ConvertResponse, String> {
        #[cfg(target_arch = "wasm32")]
        {
            use web_sys::{Blob, FormData};
            let form_data = FormData::new().map_err(|e| format!("FormData error: {e:?}"))?;
            let u8_array = js_sys::Uint8Array::from(bytes.as_slice());
            let array = js_sys::Array::new();
            array.push(&u8_array);
            let blob = Blob::new_with_u8_array_sequence(&array)
                .map_err(|e| format!("Blob error: {e:?}"))?;
            form_data
                .append_with_blob_and_filename("file", &blob, filename)
                .map_err(|e| format!("Append file error: {e:?}"))?;
            if let Some(target) = target_format {
                form_data
                    .append_with_str("target_format", &target)
                    .map_err(|e| format!("Append target error: {e:?}"))?;
            }
            if let Some(q) = quality {
                let _ = form_data.append_with_str("quality", &q.to_string());
            }
            if let Some(s) = scale {
                let _ = form_data.append_with_str("scale", &s.to_string());
            }
            if let Some(b) = bitrate {
                let _ = form_data.append_with_str("bitrate", &b);
            }

            let text = Self::wasm_post_form(&self.url("/api/convert"), &form_data).await?;
            serde_json::from_str::<ConvertResponse>(&text)
                .map_err(|e| format!("JSON parse error: {e}"))
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
            let mut form = reqwest::multipart::Form::new().part("file", part);
            if let Some(target) = target_format {
                form = form.text("target_format", target);
            }
            if let Some(q) = quality {
                form = form.text("quality", q.to_string());
            }
            if let Some(s) = scale {
                form = form.text("scale", s.to_string());
            }
            if let Some(b) = bitrate {
                form = form.text("bitrate", b);
            }

            let resp = self
                .client
                .post(self.url("/api/convert"))
                .multipart(form)
                .send()
                .await
                .map_err(|e| format!("Network error: {e}"))?;

            if !resp.status().is_success() {
                return Err(format!("HTTP error: {}", resp.status()));
            }

            resp.json::<ConvertResponse>()
                .await
                .map_err(|e| format!("JSON parse error: {e}"))
        }
    }

    pub async fn convert_file_bytes(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        target_format: Option<String>,
    ) -> Result<ConvertResponse, String> {
        self.convert_file_with_options(filename, bytes, target_format, None, None, None).await
    }

    pub async fn list_converted(&self) -> Result<ConvertListResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/convert/list"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<ConvertListResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn delete_converted(&self, filename: &str) -> Result<(), String> {
        let resp = self
            .client
            .delete(self.url(&format!(
                "/api/convert/delete/{}",
                encode_uri_component(filename)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    // ---- Vault ----

    pub async fn list_vault(&self) -> Result<Vec<VaultItem>, String> {
        let resp = self
            .client
            .get(self.url("/api/vault/list"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<Vec<VaultItem>>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn read_vault(&self, path: &str) -> Result<VaultReadResponse, String> {
        let resp = self
            .client
            .get(self.url(&format!(
                "/api/vault/read?path={}",
                encode_uri_component(path)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<VaultReadResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn create_vault(
        &self,
        path: &str,
        content: &str,
        item_type: &str,
    ) -> Result<VaultWriteResponse, String> {
        let form = reqwest::multipart::Form::new()
            .text("path", path.to_string())
            .text("content", content.to_string())
            .text("type", item_type.to_string());

        let resp = self
            .client
            .post(self.url("/api/vault/create"))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<VaultWriteResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn write_vault(
        &self,
        path: &str,
        content: &str,
    ) -> Result<VaultWriteResponse, String> {
        let form = reqwest::multipart::Form::new()
            .text("path", path.to_string())
            .text("content", content.to_string());

        let resp = self
            .client
            .post(self.url("/api/vault/write"))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<VaultWriteResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn rename_vault(
        &self,
        old_path: &str,
        new_path: &str,
    ) -> Result<VaultWriteResponse, String> {
        let form = reqwest::multipart::Form::new()
            .text("oldPath", old_path.to_string())
            .text("newPath", new_path.to_string());

        let resp = self
            .client
            .post(self.url("/api/vault/rename"))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<VaultWriteResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn delete_vault(&self, path: &str) -> Result<VaultWriteResponse, String> {
        let form = reqwest::multipart::Form::new().text("path", path.to_string());

        let resp = self
            .client
            .post(self.url("/api/vault/delete"))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<VaultWriteResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    // ---- Cloud & Home Server / NAS ----

    pub async fn get_cloud_configs(&self) -> Result<CloudConfigsResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/cloud/configs"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<CloudConfigsResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn test_cloud(&self, provider: &str) -> Result<CloudTestResponse, String> {
        let resp = self
            .client
            .post(self.url(&format!("/api/cloud/test/{provider}")))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<CloudTestResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn browse_cloud(&self, provider: &str, path: &str) -> Result<CloudBrowseResponse, String> {
        let resp = self
            .client
            .get(self.url(&format!("/api/cloud/browse/{provider}?path={}", encode_uri_component(path))))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<CloudBrowseResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn import_cloud(&self, provider: &str, remote_path: &str) -> Result<CloudImportResponse, String> {
        let payload = serde_json::json!({
            "provider": provider,
            "remote_path": remote_path,
        });

        let resp = self
            .client
            .post(self.url("/api/cloud/import"))
            .header("Content-Type", "application/json")
            .body(payload.to_string())
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<CloudImportResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }
}

/// Percent-encode a URI path segment or query value (RFC 3986 unreserved set).
pub fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

pub fn use_api_client() -> ApiClient {
    use_context::<ApiClient>()
}

pub fn provide_api_client(base_url: String) {
    let client = ApiClient::new(base_url);
    use_context_provider(|| client);
}
