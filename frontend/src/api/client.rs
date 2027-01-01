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

// Some endpoints are kept on the client for API parity even when no current view calls them yet.
#[allow(dead_code)]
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

    pub fn media_url_with_track(&self, filename: &str, audio_track: Option<usize>) -> String {
        match audio_track {
            Some(idx) if idx > 0 => self.url(&format!(
                "/uploads/{}?audio_track={idx}",
                encode_uri_component(filename)
            )),
            _ => self.media_url(filename),
        }
    }

    pub async fn get_media_tracks_and_subs(
        &self,
        filename: &str,
    ) -> Result<MediaTracksResponse, String> {
        let url = self.url(&format!(
            "/api/media/tracks/{}",
            encode_uri_component(filename)
        ));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<MediaTracksResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_media_tracks(&self, filename: &str) -> Result<Vec<MediaAudioTrack>, String> {
        Ok(self.get_media_tracks_and_subs(filename).await?.tracks)
    }

    pub fn media_subtitle_vtt_url(&self, filename: &str, sub_idx: usize) -> String {
        self.url(&format!(
            "/api/media/subtitles/{}?track={sub_idx}",
            encode_uri_component(filename)
        ))
    }

    pub fn media_audio_stream_url(&self, filename: &str, track_idx: usize) -> String {
        self.media_audio_stream_url_at(filename, track_idx, 0.0)
    }

    pub fn media_audio_stream_url_at(
        &self,
        filename: &str,
        track_idx: usize,
        start_sec: f64,
    ) -> String {
        let safe_t = if start_sec.is_finite() && start_sec > 0.05 {
            start_sec
        } else {
            0.0
        };
        self.url(&format!(
            "/api/media/audio-stream/{}?track={track_idx}&t={safe_t:.2}&live=1",
            encode_uri_component(filename)
        ))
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

    pub async fn check_update(&self) -> Result<UpdateCheckResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/system/check-update"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<UpdateCheckResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn start_update_download(
        &self,
        download_url: &str,
        asset_name: &str,
    ) -> Result<UpdateDownloadStatus, String> {
        let resp = self
            .client
            .post(self.url("/api/system/download-update"))
            .json(&serde_json::json!({
                "download_url": download_url,
                "asset_name": asset_name,
            }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<UpdateDownloadStatus>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_update_download_status(&self) -> Result<UpdateDownloadStatus, String> {
        let resp = self
            .client
            .get(self.url("/api/system/download-update/status"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<UpdateDownloadStatus>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn install_downloaded_update(&self) -> Result<UpdateInstallResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/install-update"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<UpdateInstallResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn update_storage(
        &self,
        req: &StorageUpdateRequest,
    ) -> Result<StorageUpdateResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/storage"))
            .json(req)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            let err_txt = resp
                .text()
                .await
                .unwrap_or_else(|_| "Storage update failed".to_string());
            return Err(err_txt);
        }

        resp.json::<StorageUpdateResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn pick_folder(&self) -> Result<PickFolderResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/pick-folder"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<PickFolderResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn download_converted_bytes(&self, filename: &str) -> Result<Vec<u8>, String> {
        let resp = self
            .client
            .get(self.convert_download_url(filename))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("Failed reading bytes: {e}"))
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
            resp.text()
                .map_err(|e| format!("Failed reading response text: {e:?}"))?,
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
        self.convert_file_with_options(filename, bytes, target_format, None, None, None)
            .await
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

    pub async fn list_keep_notes(&self) -> Result<Vec<crate::api::types::KeepNote>, String> {
        let resp = self
            .client
            .get(self.url("/api/vault/keep"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<Vec<crate::api::types::KeepNote>>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn save_keep_notes(
        &self,
        notes: &[crate::api::types::KeepNote],
    ) -> Result<crate::api::types::KeepSaveResponse, String> {
        let body = serde_json::to_string(notes).map_err(|e| format!("JSON error: {e}"))?;
        let resp = self
            .client
            .post(self.url("/api/vault/keep"))
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<crate::api::types::KeepSaveResponse>()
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

    pub async fn browse_cloud(
        &self,
        provider: &str,
        path: &str,
    ) -> Result<CloudBrowseResponse, String> {
        let resp = self
            .client
            .get(self.url(&format!(
                "/api/cloud/browse/{provider}?path={}",
                encode_uri_component(path)
            )))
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

    pub async fn import_cloud(
        &self,
        provider: &str,
        remote_path: &str,
    ) -> Result<CloudImportResponse, String> {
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

    pub async fn transfer_cloud(
        &self,
        provider: &str,
        direction: &str,
        items: Vec<serde_json::Value>,
        concurrency: Option<u32>,
    ) -> Result<CloudTransferResponse, String> {
        let payload = serde_json::json!({
            "provider": provider,
            "direction": direction,
            "items": items,
            "concurrency": concurrency.unwrap_or(4),
        });
        let resp = self
            .client
            .post(self.url("/api/cloud/transfer"))
            .header("Content-Type", "application/json")
            .body(payload.to_string())
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }

        resp.json::<CloudTransferResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    // ---- Shared Multipart Helper & File/PDF Studio ----

    async fn post_multipart<T: serde::de::DeserializeOwned>(
        &self,
        endpoint: &str,
        files: Vec<(&str, String, Vec<u8>)>,
        fields: Vec<(&str, String)>,
    ) -> Result<T, String> {
        #[cfg(target_arch = "wasm32")]
        {
            use web_sys::{Blob, FormData};
            let form_data = FormData::new().map_err(|e| format!("FormData error: {e:?}"))?;
            for (field, name, bytes) in files {
                let u8_array = js_sys::Uint8Array::from(bytes.as_slice());
                let array = js_sys::Array::new();
                array.push(&u8_array);
                let blob = Blob::new_with_u8_array_sequence(&array)
                    .map_err(|e| format!("Blob error: {e:?}"))?;
                form_data
                    .append_with_blob_and_filename(field, &blob, &name)
                    .map_err(|e| format!("Append file error: {e:?}"))?;
            }
            for (k, v) in fields {
                let _ = form_data.append_with_str(k, &v);
            }
            let text = Self::wasm_post_form(&self.url(endpoint), &form_data).await?;
            serde_json::from_str::<T>(&text).map_err(|e| format!("JSON parse error: {e}"))
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut form = reqwest::multipart::Form::new();
            for (field, name, bytes) in files {
                let part = reqwest::multipart::Part::bytes(bytes).file_name(name);
                form = form.part(field.to_string(), part);
            }
            for (k, v) in fields {
                form = form.text(k.to_string(), v);
            }
            let resp = self
                .client
                .post(self.url(endpoint))
                .multipart(form)
                .send()
                .await
                .map_err(|e| format!("Network error: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("HTTP error: {}", resp.status()));
            }
            resp.json::<T>()
                .await
                .map_err(|e| format!("JSON parse error: {e}"))
        }
    }

    pub async fn pdf_inspect(
        &self,
        filename: &str,
        bytes: Vec<u8>,
    ) -> Result<PdfInspectResponse, String> {
        self.post_multipart(
            "/api/pdf/inspect",
            vec![("file", filename.to_string(), bytes)],
            vec![],
        )
        .await
    }

    pub async fn pdf_inspect_with_password(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        password: &str,
    ) -> Result<PdfInspectResponse, String> {
        self.post_multipart(
            "/api/pdf/inspect",
            vec![("file", filename.to_string(), bytes)],
            vec![("password", password.to_string())],
        )
        .await
    }

    pub async fn pdf_images_to_pdf(
        &self,
        images: Vec<(String, Vec<u8>)>,
        scan_enhance: bool,
        page_size: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let files = images.into_iter().map(|(n, b)| ("files", n, b)).collect();
        let fields = vec![
            (
                "scan_enhance",
                if scan_enhance { "true" } else { "false" }.to_string(),
            ),
            ("page_size", page_size.to_string()),
            ("output_name", output_name.to_string()),
        ];
        self.post_multipart("/api/pdf/images-to-pdf", files, fields)
            .await
    }

    pub async fn pdf_merge(
        &self,
        pdfs: Vec<(String, Vec<u8>)>,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let files = pdfs.into_iter().map(|(n, b)| ("files", n, b)).collect();
        self.post_multipart(
            "/api/pdf/merge",
            files,
            vec![("output_name", output_name.to_string())],
        )
        .await
    }

    pub async fn pdf_organize(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        pages_spec: &str,
        rotate_deg: i32,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/organize",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("pages_spec", pages_spec.to_string()),
                ("rotate_deg", rotate_deg.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_page_numbers(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        position: &str,
        template: &str,
        start_num: i32,
        font_size: i32,
        watermark: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/page-numbers",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("position", position.to_string()),
                ("template", template.to_string()),
                ("start_num", start_num.to_string()),
                ("font_size", font_size.to_string()),
                ("watermark", watermark.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_stamp_image(
        &self,
        pdf_name: &str,
        pdf_bytes: Vec<u8>,
        image_file: Option<(String, Vec<u8>)>,
        signature_data_url: Option<String>,
        page_spec: &str,
        x_pct: f64,
        y_pct: f64,
        width_pct: f64,
        caption: &str,
        remove_white_bg: bool,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let mut files = vec![("file", pdf_name.to_string(), pdf_bytes)];
        if let Some((iname, ibytes)) = image_file {
            files.push(("image", iname, ibytes));
        }
        let mut fields = vec![
            ("page_spec", page_spec.to_string()),
            ("x_pct", x_pct.to_string()),
            ("y_pct", y_pct.to_string()),
            ("width_pct", width_pct.to_string()),
            ("caption", caption.to_string()),
            (
                "remove_white_bg",
                if remove_white_bg { "true" } else { "false" }.to_string(),
            ),
            ("output_name", output_name.to_string()),
        ];
        if let Some(sig) = signature_data_url {
            fields.push(("signature_data_url", sig));
        }
        self.post_multipart("/api/pdf/stamp-image", files, fields)
            .await
    }

    pub async fn pdf_annotate_text(
        &self,
        pdf_name: &str,
        pdf_bytes: Vec<u8>,
        page_num: usize,
        text: &str,
        x_pct: f64,
        y_pct: f64,
        font_size: i32,
        color_hex: &str,
        whiteout_bg: bool,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/annotate-text",
            vec![("file", pdf_name.to_string(), pdf_bytes)],
            vec![
                ("page_num", page_num.to_string()),
                ("text", text.to_string()),
                ("x_pct", x_pct.to_string()),
                ("y_pct", y_pct.to_string()),
                ("font_size", font_size.to_string()),
                ("color_hex", color_hex.to_string()),
                (
                    "whiteout_bg",
                    if whiteout_bg { "true" } else { "false" }.to_string(),
                ),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_ocr(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        output_format: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/ocr",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("output_format", output_format.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_apply_cards(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        cards: &[crate::api::types::PdfPageCardPlan],
        password: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let cards_json = serde_json::to_string(cards).map_err(|e| format!("JSON error: {e}"))?;
        self.post_multipart(
            "/api/pdf/apply-cards",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("cards_json", cards_json),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_markup(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        items: &[crate::api::types::PdfMarkupItem],
        password: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let items_json = serde_json::to_string(items).map_err(|e| format!("JSON error: {e}"))?;
        self.post_multipart(
            "/api/pdf/markup",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("items_json", items_json),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_security_meta(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        title: &str,
        author: &str,
        subject: &str,
        current_password: &str,
        new_password: &str,
        remove_password: bool,
        clean_rewrite: bool,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/security-meta",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("title", title.to_string()),
                ("author", author.to_string()),
                ("subject", subject.to_string()),
                ("current_password", current_password.to_string()),
                ("new_password", new_password.to_string()),
                (
                    "remove_password",
                    if remove_password { "true" } else { "false" }.to_string(),
                ),
                (
                    "clean_rewrite",
                    if clean_rewrite { "true" } else { "false" }.to_string(),
                ),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_split_zip(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        chunk_size: usize,
        password: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        self.post_multipart(
            "/api/pdf/split-zip",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("chunk_size", chunk_size.to_string()),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_render_page(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        page_num: usize,
        zoom: f64,
        password: &str,
        hidden_layers: &[String],
    ) -> Result<PdfRenderPageResponse, String> {
        let hidden_json = serde_json::to_string(hidden_layers).unwrap_or_else(|_| "[]".to_string());
        self.post_multipart(
            "/api/pdf/render-page",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("page_num", page_num.to_string()),
                ("zoom", format!("{zoom:.2}")),
                ("password", password.to_string()),
                ("hidden_layers_json", hidden_json),
            ],
        )
        .await
    }

    pub async fn pdf_extract_attachment(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        attachment_name: &str,
        password: &str,
    ) -> Result<PdfAttachmentExtractResponse, String> {
        self.post_multipart(
            "/api/pdf/attachment/extract",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("name", attachment_name.to_string()),
                ("password", password.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_xfdf_export(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        password: &str,
    ) -> Result<PdfXfdfExportResponse, String> {
        self.post_multipart(
            "/api/pdf/xfdf/export",
            vec![("file", filename.to_string(), bytes)],
            vec![("password", password.to_string())],
        )
        .await
    }

    pub async fn pdf_xfdf_import(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        xfdf_xml: &str,
        output_name: &str,
        password: &str,
    ) -> Result<PdfXfdfImportResponse, String> {
        self.post_multipart(
            "/api/pdf/xfdf/import",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("xfdf_xml", xfdf_xml.to_string()),
                ("output_name", output_name.to_string()),
                ("password", password.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_thumbnails(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        max_pages: usize,
        password: &str,
    ) -> Result<PdfThumbnailsResponse, String> {
        self.post_multipart(
            "/api/pdf/thumbnails",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("max_pages", max_pages.to_string()),
                ("password", password.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_search(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        query: &str,
        password: &str,
    ) -> Result<PdfSearchResponse, String> {
        self.post_multipart(
            "/api/pdf/search",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("query", query.to_string()),
                ("password", password.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_compress(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        password: &str,
        output_name: &str,
    ) -> Result<PdfCompressResponse, String> {
        self.post_multipart(
            "/api/pdf/compress",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_compare(
        &self,
        name_a: &str,
        bytes_a: Vec<u8>,
        name_b: &str,
        bytes_b: Vec<u8>,
        password_a: &str,
        password_b: &str,
    ) -> Result<PdfCompareResponse, String> {
        self.post_multipart(
            "/api/pdf/compare",
            vec![
                ("file_a", name_a.to_string(), bytes_a),
                ("file_b", name_b.to_string(), bytes_b),
            ],
            vec![
                ("password_a", password_a.to_string()),
                ("password_b", password_b.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_forms_inspect(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        password: &str,
    ) -> Result<PdfFormsInspectResponse, String> {
        self.post_multipart(
            "/api/pdf/forms/inspect",
            vec![("file", filename.to_string(), bytes)],
            vec![("password", password.to_string())],
        )
        .await
    }

    pub async fn pdf_forms_apply(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        fill_values: &std::collections::HashMap<String, String>,
        new_fields: &[crate::api::types::PdfNewFormField],
        flatten: bool,
        password: &str,
        output_name: &str,
    ) -> Result<PdfOpResponse, String> {
        let fill_json =
            serde_json::to_string(fill_values).map_err(|e| format!("JSON error: {e}"))?;
        let new_json = serde_json::to_string(new_fields).map_err(|e| format!("JSON error: {e}"))?;
        self.post_multipart(
            "/api/pdf/forms/apply",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("fill_values_json", fill_json),
                ("new_fields_json", new_json),
                (
                    "flatten",
                    if flatten { "true" } else { "false" }.to_string(),
                ),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn convert_submit_job(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        target_format: Option<String>,
        quality: Option<u32>,
        scale: Option<u32>,
        bitrate: Option<String>,
    ) -> Result<ConvertJobSubmitResponse, String> {
        let mut fields = Vec::new();
        if let Some(t) = target_format {
            fields.push(("target_format", t));
        }
        if let Some(q) = quality {
            fields.push(("quality", q.to_string()));
        }
        if let Some(s) = scale {
            fields.push(("scale", s.to_string()));
        }
        if let Some(b) = bitrate {
            fields.push(("bitrate", b));
        }
        self.post_multipart(
            "/api/convert/jobs",
            vec![("file", filename.to_string(), bytes)],
            fields,
        )
        .await
    }

    pub async fn convert_job_status(
        &self,
        job_id: &str,
    ) -> Result<ConvertJobStatusResponse, String> {
        let resp = self
            .client
            .get(self.url(&format!(
                "/api/convert/jobs/{}",
                encode_uri_component(job_id)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<ConvertJobStatusResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn convert_cancel_job(
        &self,
        job_id: &str,
    ) -> Result<ConvertJobStatusResponse, String> {
        let resp = self
            .client
            .post(self.url(&format!(
                "/api/convert/jobs/{}/cancel",
                encode_uri_component(job_id)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<ConvertJobStatusResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn trim_media(
        &self,
        filename: &str,
        source_area: &str,
        start_sec: f64,
        end_sec: f64,
        output_name: &str,
    ) -> Result<MediaTrimResponse, String> {
        self.post_multipart(
            "/api/media/trim",
            vec![],
            vec![
                ("filename", filename.to_string()),
                ("source_area", source_area.to_string()),
                ("start_sec", format!("{start_sec:.3}")),
                ("end_sec", format!("{end_sec:.3}")),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_cert_sign(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        pfx_file: Option<(String, Vec<u8>)>,
        pfx_password: &str,
        signer_name: &str,
        reason: &str,
        location: &str,
        page_num: usize,
        password: &str,
        output_name: &str,
    ) -> Result<PdfCertSignResponse, String> {
        let mut files = vec![("file", filename.to_string(), bytes)];
        if let Some((pname, pbytes)) = pfx_file {
            files.push(("pfx_file", pname, pbytes));
        }
        self.post_multipart(
            "/api/pdf/cert/sign",
            files,
            vec![
                ("pfx_password", pfx_password.to_string()),
                ("signer_name", signer_name.to_string()),
                ("reason", reason.to_string()),
                ("location", location.to_string()),
                ("page_num", page_num.to_string()),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_cert_inspect(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        password: &str,
    ) -> Result<PdfCertInspectResponse, String> {
        self.post_multipart(
            "/api/pdf/cert/inspect",
            vec![("file", filename.to_string(), bytes)],
            vec![("password", password.to_string())],
        )
        .await
    }

    pub async fn pdf_standards(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        fix_issues: bool,
        password: &str,
        output_name: &str,
    ) -> Result<PdfStandardsResponse, String> {
        self.post_multipart(
            "/api/pdf/standards",
            vec![("file", filename.to_string(), bytes)],
            vec![
                (
                    "fix_issues",
                    if fix_issues { "true" } else { "false" }.to_string(),
                ),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn pdf_guided_pipeline(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        steps: &[serde_json::Value],
        password: &str,
        output_name: &str,
    ) -> Result<PdfGuidedPipelineResponse, String> {
        let steps_json = serde_json::to_string(steps).map_err(|e| format!("JSON error: {e}"))?;
        self.post_multipart(
            "/api/pdf/guided-pipeline",
            vec![("file", filename.to_string(), bytes)],
            vec![
                ("steps_json", steps_json),
                ("password", password.to_string()),
                ("output_name", output_name.to_string()),
            ],
        )
        .await
    }

    pub async fn search_vault(&self, query: &str) -> Result<Vec<VaultSearchHit>, String> {
        let q = encode_uri_component(query);
        let url = self.url(&format!("/api/vault/search?q={q}&limit=12"));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        let parsed: VaultSearchResponse = resp
            .json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))?;
        Ok(parsed.results)
    }

    pub async fn list_vault_snapshots(&self, path: &str) -> Result<Vec<VaultSnapshotItem>, String> {
        let p = encode_uri_component(path);
        let url = self.url(&format!("/api/vault/snapshots?path={p}"));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        let parsed: VaultSnapshotsResponse = resp
            .json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))?;
        Ok(parsed.snapshots)
    }

    pub async fn restore_vault_snapshot(
        &self,
        path: &str,
        snap_id: &str,
    ) -> Result<VaultSnapshotRestoreResponse, String> {
        let url = self.url("/api/vault/snapshots/restore");
        let resp = self
            .client
            .post(url)
            .form(&[("path", path), ("snapId", snap_id)])
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            let err_txt = resp
                .text()
                .await
                .unwrap_or_else(|_| "Snapshot restore failed".to_string());
            return Err(err_txt);
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub fn backup_export_url(&self) -> String {
        self.url("/api/backup/export")
    }

    pub fn vault_export_url(&self, path: &str, fmt: &str) -> String {
        self.url(&format!(
            "/api/vault/export?path={}&format={}",
            encode_uri_component(path),
            encode_uri_component(fmt)
        ))
    }

    pub async fn get_settings(&self) -> Result<AppSettings, String> {
        let resp = self
            .client
            .get(self.url("/api/settings"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn patch_settings(&self, patch: &serde_json::Value) -> Result<AppSettings, String> {
        let resp = self
            .client
            .patch(self.url("/api/settings"))
            .json(patch)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        let parsed: AppSettingsPatchResponse = resp
            .json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))?;
        Ok(parsed.settings)
    }

    pub async fn list_vault_tags(&self) -> Result<Vec<VaultTagItem>, String> {
        let resp = self
            .client
            .get(self.url("/api/vault/tags"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        let parsed: VaultTagsResponse = resp
            .json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))?;
        Ok(parsed.tags)
    }

    pub async fn open_daily_note(&self) -> Result<VaultDailyResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/vault/daily"))
            .form(&[("date", "")])
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn list_vault_templates(&self) -> Result<Vec<VaultTemplateItem>, String> {
        let resp = self
            .client
            .get(self.url("/api/vault/templates"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        let parsed: VaultTemplatesResponse = resp
            .json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))?;
        Ok(parsed.templates)
    }

    pub async fn apply_vault_template(
        &self,
        template_id: &str,
        title: &str,
        path: &str,
    ) -> Result<VaultTemplateApplyResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/vault/templates/apply"))
            .form(&[
                ("templateId", template_id),
                ("title", title),
                ("path", path),
            ])
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn import_vault_bundle(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        folder: &str,
    ) -> Result<VaultImportResponse, String> {
        self.post_multipart(
            "/api/vault/import",
            vec![("file", filename.to_string(), bytes)],
            vec![("folder", folder.to_string())],
        )
        .await
    }

    pub async fn ask_vault_ai(
        &self,
        prompt: &str,
        note_path: &str,
    ) -> Result<VaultAiResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/vault/ai/ask"))
            .form(&[("prompt", prompt), ("notePath", note_path)])
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    // ---- Normal Wireless Streaming, Movie Party & Projector Mode ----

    pub async fn enable_normal_stream(
        &self,
        filename: &str,
    ) -> Result<NormalStreamEnableResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/stream/normal/enable"))
            .json(&serde_json::json!({ "filename": filename }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn disable_normal_stream(&self, filename: &str) -> Result<(), String> {
        let _ = self
            .client
            .post(self.url("/api/stream/normal/disable"))
            .json(&serde_json::json!({ "filename": filename }))
            .send()
            .await;
        Ok(())
    }

    pub async fn get_watch_stream(&self, filename: &str) -> Result<WatchStreamInfo, String> {
        let resp = self
            .client
            .get(self.url(&format!("/api/watch/{}", encode_uri_component(filename))))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let msg = resp.text().await.unwrap_or_default();
            return Err(format!("{status}: {msg}"));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn create_party(
        &self,
        filename: &str,
        auth_mode: &str,
        position_sec: f64,
        is_playing: bool,
        duration_sec: f64,
        audio_track: usize,
        projector_mode: bool,
    ) -> Result<PartyCreateResponse, String> {
        let body = serde_json::json!({
            "filename": filename,
            "auth_mode": auth_mode,
            "position_sec": position_sec,
            "is_playing": is_playing,
            "duration_sec": duration_sec,
            "audio_track": audio_track,
            "projector_mode": projector_mode,
        });
        let resp = self
            .client
            .post(self.url("/api/party/create"))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_party_info(&self, party_id: &str) -> Result<PartyPublicInfo, String> {
        let resp = self
            .client
            .get(self.url(&format!(
                "/api/party/{}/info",
                encode_uri_component(party_id)
            )))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let msg = resp.text().await.unwrap_or_default();
            return Err(format!("{status}: {msg}"));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn join_party(
        &self,
        party_id: &str,
        otp: &str,
        qr_token: &str,
    ) -> Result<PartyJoinResponse, String> {
        let body = serde_json::json!({
            "otp": otp,
            "qr_token": qr_token,
        });
        let resp = self
            .client
            .post(self.url(&format!(
                "/api/party/{}/join",
                encode_uri_component(party_id)
            )))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let msg = resp.text().await.unwrap_or_default();
            return Err(format!("{status}: {msg}"));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_party_state(
        &self,
        party_id: &str,
        host_secret: Option<&str>,
    ) -> Result<PartySyncState, String> {
        let mut path = format!("/api/party/{}/state", encode_uri_component(party_id));
        if let Some(sec) = host_secret {
            if !sec.is_empty() {
                path.push_str(&format!("?host_secret={}", encode_uri_component(sec)));
            }
        }
        let resp = self
            .client
            .get(self.url(&path))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn control_party(
        &self,
        party_id: &str,
        host_secret: &str,
        action: &str,
        position_sec: Option<f64>,
        playback_rate: Option<f64>,
        audio_track: Option<usize>,
        duration_sec: Option<f64>,
        projector_mode: Option<bool>,
        auth_mode: Option<&str>,
    ) -> Result<PartySyncState, String> {
        let mut body = serde_json::Map::new();
        body.insert(
            "host_secret".into(),
            serde_json::Value::String(host_secret.to_string()),
        );
        body.insert(
            "action".into(),
            serde_json::Value::String(action.to_string()),
        );
        if let Some(p) = position_sec {
            body.insert("position_sec".into(), serde_json::json!(p));
        }
        if let Some(r) = playback_rate {
            body.insert("playback_rate".into(), serde_json::json!(r));
        }
        if let Some(a) = audio_track {
            body.insert("audio_track".into(), serde_json::json!(a));
        }
        if let Some(d) = duration_sec {
            body.insert("duration_sec".into(), serde_json::json!(d));
        }
        if let Some(pm) = projector_mode {
            body.insert("projector_mode".into(), serde_json::json!(pm));
        }
        if let Some(am) = auth_mode {
            body.insert(
                "auth_mode".into(),
                serde_json::Value::String(am.to_string()),
            );
        }
        let resp = self
            .client
            .post(self.url(&format!(
                "/api/party/{}/control",
                encode_uri_component(party_id)
            )))
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub fn party_events_url(&self, party_id: &str, host_secret: Option<&str>) -> String {
        let mut path = format!("/api/party/{}/events", encode_uri_component(party_id));
        if let Some(sec) = host_secret {
            if !sec.is_empty() {
                path.push_str(&format!("?host_secret={}", encode_uri_component(sec)));
            }
        }
        self.url(&path)
    }

    pub async fn set_projector_mode(
        &self,
        enabled: bool,
    ) -> Result<ProjectorStateResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/projector"))
            .json(&serde_json::json!({ "enabled": enabled }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn list_local_folders(&self) -> Result<LocalMediaFoldersResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/media/local-folders"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn list_local_folder_items(
        &self,
        folder_id: &str,
    ) -> Result<LocalFolderItemsResponse, String> {
        let url = self.url(&format!(
            "/api/media/local-folders/{}",
            encode_uri_component(folder_id)
        ));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn request_local_media_permission(&self) -> Result<(), String> {
        let resp = self
            .client
            .post(self.url("/api/media/local-folders/request-permission"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    pub async fn add_local_media_root(
        &self,
        path: &str,
    ) -> Result<LocalMediaFoldersResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/media/local-folders/add-root"))
            .json(&serde_json::json!({ "path": path }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub fn local_stream_url(&self, item_url: &str) -> String {
        if item_url.starts_with("http://") || item_url.starts_with("https://") {
            item_url.to_string()
        } else {
            self.url(item_url)
        }
    }

    pub fn local_media_url_with_track(
        &self,
        item_url: &str,
        audio_track: Option<usize>,
    ) -> String {
        let base = self.local_stream_url(item_url);
        match audio_track {
            Some(idx) if idx > 0 => {
                let sep = if base.contains('?') { '&' } else { '?' };
                format!("{base}{sep}audio_track={idx}")
            }
            _ => base,
        }
    }

    pub async fn set_local_favorite(
        &self,
        item_id: &str,
        favorite: bool,
    ) -> Result<LocalMediaActionResult, String> {
        let resp = self
            .client
            .post(self.url("/api/media/local-favorite"))
            .json(&serde_json::json!({ "item_id": item_id, "favorite": favorite }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn list_system_trash(&self) -> Result<SystemTrashResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/media/system-trash"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn restore_system_trash(
        &self,
        item_id: &str,
    ) -> Result<LocalMediaActionResult, String> {
        let resp = self
            .client
            .post(self.url("/api/media/system-trash/restore"))
            .json(&serde_json::json!({ "item_id": item_id }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn trash_local_media(
        &self,
        item_ids: &[String],
    ) -> Result<LocalMediaActionResult, String> {
        let resp = self
            .client
            .post(self.url("/api/media/local-trash"))
            .json(&serde_json::json!({ "item_ids": item_ids }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_local_media_item(&self, item_id: &str) -> Result<LocalFolderItem, String> {
        let url = self.url(&format!(
            "/api/media/local-item/{}",
            encode_uri_component(item_id)
        ));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<LocalFolderItem>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn pick_file(&self) -> Result<PickFileResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/pick-file"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<PickFileResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn pick_files(&self) -> Result<PickFilesResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/system/pick-files"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<PickFilesResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_local_media_tracks_and_subs(
        &self,
        item_id: &str,
    ) -> Result<MediaTracksResponse, String> {
        let url = self.url(&format!(
            "/api/media/local-tracks/{}",
            encode_uri_component(item_id)
        ));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<MediaTracksResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub fn local_subtitle_vtt_url(&self, item_id: &str, sub_idx: usize) -> String {
        self.url(&format!(
            "/api/media/local-subtitles/{}?track={sub_idx}",
            encode_uri_component(item_id)
        ))
    }

    pub fn local_audio_stream_url(&self, item_id: &str, track_idx: usize) -> String {
        self.local_audio_stream_url_at(item_id, track_idx, 0.0)
    }

    pub fn local_audio_stream_url_at(
        &self,
        item_id: &str,
        track_idx: usize,
        start_sec: f64,
    ) -> String {
        let safe_t = if start_sec.is_finite() && start_sec > 0.05 {
            start_sec
        } else {
            0.0
        };
        self.url(&format!(
            "/api/media/local-audio-stream/{}?track={track_idx}&t={safe_t:.2}&live=1",
            encode_uri_component(item_id)
        ))
    }

    pub async fn get_local_media_tracks(
        &self,
        item_id: &str,
    ) -> Result<Vec<MediaAudioTrack>, String> {
        Ok(self.get_local_media_tracks_and_subs(item_id).await?.tracks)
    }

    pub async fn create_transfer(
        &self,
        files: &[String],
    ) -> Result<TransferCreateResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/transfer/create"))
            .json(&serde_json::json!({ "files": files }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn get_transfer_info(
        &self,
        session_id: &str,
        token: &str,
    ) -> Result<TransferInfoResponse, String> {
        let path = format!(
            "/api/transfer/{}/info?tk={}",
            encode_uri_component(session_id),
            encode_uri_component(token)
        );
        let resp = self
            .client
            .get(self.url(&path))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn join_transfer(
        &self,
        session_id: &str,
        pin: &str,
        token: &str,
    ) -> Result<TransferJoinResponse, String> {
        let path = format!("/api/transfer/{}/join", encode_uri_component(session_id));
        let resp = self
            .client
            .post(self.url(&path))
            .json(&serde_json::json!({ "pin": pin, "token": token }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn list_transfer_files(
        &self,
        session_id: &str,
        token: &str,
    ) -> Result<TransferFilesResponse, String> {
        let path = format!(
            "/api/transfer/{}/files?tk={}",
            encode_uri_component(session_id),
            encode_uri_component(token)
        );
        let resp = self
            .client
            .get(self.url(&path))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn upload_transfer_files(
        &self,
        session_id: &str,
        token: &str,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        let path = format!(
            "/api/transfer/{}/upload?tk={}",
            encode_uri_component(session_id),
            encode_uri_component(token)
        );
        let mut form = reqwest::multipart::Form::new();
        for (name, bytes) in files {
            let part = reqwest::multipart::Part::bytes(bytes).file_name(name);
            form = form.part("files", part);
        }
        let resp = self
            .client
            .post(self.url(&path))
            .multipart(form)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    pub fn transfer_download_url(&self, session_id: &str, file_id: &str, token: &str) -> String {
        let path = format!(
            "/api/transfer/{}/download/{}?tk={}",
            encode_uri_component(session_id),
            encode_uri_component(file_id),
            encode_uri_component(token)
        );
        self.url(&path)
    }

    pub async fn stop_transfer(&self, session_id: &str) -> Result<(), String> {
        let path = format!("/api/transfer/{}/stop", encode_uri_component(session_id));
        let resp = self
            .client
            .post(self.url(&path))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        Ok(())
    }

    // ---- File Manager (Phase A) ----

    pub fn fs_raw_url(&self, path: &str) -> String {
        self.url(&format!(
            "/api/fs/raw?path={}",
            encode_uri_component(path)
        ))
    }

    pub fn fs_download_url(&self, path: &str) -> String {
        self.fs_raw_url(path)
    }

    pub fn fs_thumbnail_url(&self, path: &str, size: usize, version: u64) -> String {
        self.url(&format!(
            "/api/fs/thumbnail?path={}&size={}&v={}",
            encode_uri_component(path),
            size,
            version
        ))
    }

    pub async fn fs_fetch_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        let resp = self
            .client
            .get(self.fs_raw_url(path))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(fs_error_detail(resp).await);
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Read error: {e}"))?;
        Ok(bytes.to_vec())
    }

    pub async fn fs_roots(&self) -> Result<FsRootsResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/roots"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn cleaner_scan(
        &self,
        path: &str,
        limit: usize,
        include_hidden: bool,
    ) -> Result<CleanerScanResponse, String> {
        let url = format!(
            "/api/cleaner/scan?path={}&limit={}&include_hidden={}",
            encode_uri_component(path),
            limit,
            if include_hidden { "true" } else { "false" }
        );
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn cleaner_duplicates(
        &self,
        path: &str,
        min_size: u64,
        include_hidden: bool,
    ) -> Result<CleanerDuplicatesResponse, String> {
        let url = format!(
            "/api/cleaner/duplicates?path={}&min_size={}&include_hidden={}",
            encode_uri_component(path),
            min_size,
            if include_hidden { "true" } else { "false" }
        );
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn cleaner_leftovers(&self) -> Result<CleanerLeftoversResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/cleaner/leftovers"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn cleaner_leftovers_delete(
        &self,
        paths: &[String],
    ) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/cleaner/leftovers/delete"))
            .json(&serde_json::json!({ "paths": paths }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn performance_snapshot(&self) -> Result<PerformanceSnapshot, String> {
        let resp = self
            .client
            .get(self.url("/api/performance/snapshot"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn performance_ports(&self) -> Result<PerformancePortsResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/performance/ports"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<PerformancePortsResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn performance_locks(&self, path: &str) -> Result<PerformanceLocksResponse, String> {
        let url = self.url(&format!(
            "/api/performance/locks?path={}",
            encode_uri_component(path)
        ));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<PerformanceLocksResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn performance_startup(&self) -> Result<PerformanceStartupResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/performance/startup"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("HTTP error: {}", resp.status()));
        }
        resp.json::<PerformanceStartupResponse>()
            .await
            .map_err(|e| format!("JSON parse error: {e}"))
    }

    pub async fn fs_category_counts(&self) -> Result<FsCategoryCountsResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/category-counts"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_list(
        &self,
        path: &str,
        sort: &str,
        order: &str,
        show_hidden: bool,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<FsListResponse, String> {
        let mut url = format!(
            "/api/fs/list?path={}&sort={}&order={}&show_hidden={}&limit={}",
            encode_uri_component(path),
            encode_uri_component(sort),
            encode_uri_component(order),
            if show_hidden { "true" } else { "false" },
            limit
        );
        if let Some(c) = cursor {
            url.push_str(&format!("&cursor={}", encode_uri_component(c)));
        }
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_stat(&self, path: &str, recursive: bool) -> Result<FsStatResponse, String> {
        let url = format!(
            "/api/fs/stat?path={}&recursive={}",
            encode_uri_component(path),
            if recursive { "true" } else { "false" }
        );
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_mkdir(&self, parent: &str, name: &str) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/mkdir"))
            .json(&serde_json::json!({ "parent": parent, "name": name }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_rename(&self, path: &str, new_name: &str) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/rename"))
            .json(&serde_json::json!({ "path": path, "new_name": new_name }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_copy(&self, sources: &[String], dest: &str) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/copy"))
            .json(&serde_json::json!({ "sources": sources, "dest": dest }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_move(&self, sources: &[String], dest: &str) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/move"))
            .json(&serde_json::json!({ "sources": sources, "dest": dest }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_delete(&self, paths: &[String], trash: bool) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/delete"))
            .json(&serde_json::json!({ "paths": paths, "trash": trash }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_journal(&self) -> Result<FsJournalInfo, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/journal"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_trash_list(&self) -> Result<FsTrashResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/trash"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_trash_restore(&self, stored: &str) -> Result<serde_json::Value, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/trash/restore"))
            .json(&serde_json::json!({ "stored": stored }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_trash_delete(&self, stored: &[String]) -> Result<serde_json::Value, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/trash/delete"))
            .json(&serde_json::json!({ "stored": stored }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_trash_empty(&self) -> Result<serde_json::Value, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/trash/empty"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_undo(&self) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/undo"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_redo(&self) -> Result<FsOpResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/redo"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_text(&self, path: &str, max_bytes: usize) -> Result<FsTextResponse, String> {
        let url = format!(
            "/api/fs/text?path={}&max_bytes={}",
            encode_uri_component(path),
            max_bytes
        );
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_office_preview(&self, path: &str) -> Result<OfficePreviewResponse, String> {
        let url = format!("/api/fs/office-preview?path={}", encode_uri_component(path));
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_pdf_info(&self, path: &str) -> Result<usize, String> {
        let url = format!("/api/fs/pdf-info?path={}", encode_uri_component(path));
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        let val: serde_json::Value = fs_parse_json(resp).await?;
        val.get("page_count")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize)
            .ok_or_else(|| "Missing page_count in PDF info response".to_string())
    }

    pub fn fs_pdf_page_url(&self, path: &str, page: usize, scale: f64) -> String {
        self.url(&format!(
            "/api/fs/pdf-page?path={}&page={}&scale={scale:.2}",
            encode_uri_component(path),
            page
        ))
    }

    pub async fn fs_open_local_media(
        &self,
        path: &str,
    ) -> Result<FsOpenLocalMediaResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/media/open-local-file"))
            .json(&serde_json::json!({ "path": path }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    // ---- File Manager (Phase B): job queue, batch rename & shelf ----

    pub async fn fs_jobs_list(&self) -> Result<FsJobsResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/jobs"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_job_submit(
        &self,
        kind: &str,
        sources: &[String],
        dest: Option<&str>,
        trash: bool,
        conflict_policy: &str,
    ) -> Result<FsJob, String> {
        let url = format!("/api/fs/jobs/{}", kind);
        let resp = self
            .client
            .post(self.url(&url))
            .json(&serde_json::json!({
                "sources": sources,
                "dest": dest,
                "trash": trash,
                "conflict_policy": conflict_policy,
            }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_job_pause(&self, job_id: &str) -> Result<FsJob, String> {
        self.fs_job_action(job_id, "pause").await
    }

    pub async fn fs_job_resume(&self, job_id: &str) -> Result<FsJob, String> {
        self.fs_job_action(job_id, "resume").await
    }

    pub async fn fs_job_cancel(&self, job_id: &str) -> Result<FsJob, String> {
        self.fs_job_action(job_id, "cancel").await
    }

    async fn fs_job_action(&self, job_id: &str, action: &str) -> Result<FsJob, String> {
        let url = format!(
            "/api/fs/jobs/{}/{}",
            encode_uri_component(job_id),
            action
        );
        let resp = self
            .client
            .post(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_job_resolve(
        &self,
        job_id: &str,
        action: &str,
        apply_to_all: bool,
    ) -> Result<FsJob, String> {
        let url = format!("/api/fs/jobs/{}/resolve", encode_uri_component(job_id));
        let resp = self
            .client
            .post(self.url(&url))
            .json(&serde_json::json!({ "action": action, "apply_to_all": apply_to_all }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_batch_rename(
        &self,
        req: &FsBatchRenameRequest,
    ) -> Result<FsBatchRenameResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/batch-rename"))
            .json(req)
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_list(&self) -> Result<FsShelfResponse, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/shelf"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_add(&self, paths: &[String]) -> Result<FsShelfResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/add"))
            .json(&serde_json::json!({ "paths": paths }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_remove(&self, paths: &[String]) -> Result<FsShelfResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/remove"))
            .json(&serde_json::json!({ "paths": paths }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_clear(&self) -> Result<FsShelfResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/clear"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_copy(
        &self,
        dest: &str,
        conflict_policy: &str,
    ) -> Result<FsJob, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/copy"))
            .json(&serde_json::json!({ "dest": dest, "conflict_policy": conflict_policy }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_move(
        &self,
        dest: &str,
        conflict_policy: &str,
    ) -> Result<FsJob, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/move"))
            .json(&serde_json::json!({ "dest": dest, "conflict_policy": conflict_policy }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_zip(&self, dest: &str, name: &str) -> Result<FsZipResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/zip"))
            .json(&serde_json::json!({ "dest": dest, "name": name }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_convert(
        &self,
        target_format: Option<&str>,
    ) -> Result<FsShelfConvertResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/convert"))
            .json(&serde_json::json!({ "target_format": target_format }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_shelf_transfer(&self) -> Result<FsShelfTransferResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/shelf/transfer"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_quick_share(
        &self,
        paths: &[String],
    ) -> Result<FsShelfTransferResponse, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/quick-share"))
            .json(&serde_json::json!({ "paths": paths }))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    // ---- File Manager (Phase C): search, index, archive extraction ----

    pub async fn fs_search(
        &self,
        query: &str,
        root: Option<&str>,
        limit: usize,
        show_hidden: bool,
    ) -> Result<FsSearchResponse, String> {
        let mut url = format!(
            "/api/fs/search?q={}&limit={}&show_hidden={}",
            encode_uri_component(query),
            limit,
            if show_hidden { "true" } else { "false" }
        );
        if let Some(r) = root.filter(|r| !r.trim().is_empty()) {
            url.push_str(&format!("&root={}", encode_uri_component(r)));
        }
        let resp = self
            .client
            .get(self.url(&url))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_index_status(&self) -> Result<FsIndexStatus, String> {
        let resp = self
            .client
            .get(self.url("/api/fs/index/status"))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_index_rebuild(&self) -> Result<FsIndexStatus, String> {
        let resp = self
            .client
            .post(self.url("/api/fs/index/rebuild"))
            .json(&serde_json::json!({}))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_index_config(
        &self,
        enabled: Option<bool>,
        roots: Option<&[String]>,
        content_search: Option<bool>,
    ) -> Result<FsIndexStatus, String> {
        let mut body = serde_json::Map::new();
        if let Some(e) = enabled {
            body.insert("enabled".to_string(), serde_json::json!(e));
        }
        if let Some(r) = roots {
            body.insert("roots".to_string(), serde_json::json!(r));
        }
        if let Some(c) = content_search {
            body.insert("content_search".to_string(), serde_json::json!(c));
        }
        let resp = self
            .client
            .post(self.url("/api/fs/index/config"))
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }

    pub async fn fs_archive_extract(
        &self,
        path: &str,
        dest: &str,
        entries: Option<&[String]>,
    ) -> Result<FsArchiveExtractResponse, String> {
        let mut body = serde_json::Map::new();
        body.insert("path".to_string(), serde_json::json!(path));
        body.insert("dest".to_string(), serde_json::json!(dest));
        if let Some(list) = entries {
            body.insert("entries".to_string(), serde_json::json!(list));
        }
        let resp = self
            .client
            .post(self.url("/api/fs/archive/extract"))
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(|e| format!("Network error: {e}"))?;
        fs_parse_json(resp).await
    }
}

async fn fs_error_detail(resp: reqwest::Response) -> String {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("detail")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| format!("HTTP error: {status}"))
}

async fn fs_parse_json<T: serde::de::DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, String> {
    let status = resp.status();
    if !status.is_success() {
        return Err(fs_error_detail(resp).await);
    }
    resp.json::<T>()
        .await
        .map_err(|e| format!("JSON parse error: {e}"))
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
