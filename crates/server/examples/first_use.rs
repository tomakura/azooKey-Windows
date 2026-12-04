use hyper_util::rt::TokioIo;
use serde_json::json;
use shared::proto::{azookey_service_client::AzookeyServiceClient, *};
use std::time::Instant;
use tokio::net::windows::named_pipe::ClientOptions;
use tonic::transport::Endpoint;
use tower::service_fn;

// Run against a freshly started engine: the first sentence shows what the startup warm-up
// leaves for the user's first conversion; the others show the steady state.
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("AZOOKEY_INSTANCE")
        .unwrap_or_default()
        .is_empty()
    {
        return Err("Set AZOOKEY_INSTANCE to an isolated test instance".into());
    }
    let channel = Endpoint::try_from("http://localhost")?
        .connect_with_connector(service_fn(|_| async {
            ClientOptions::new()
                .open(shared::pipe_path("azookey_server"))
                .map(TokioIo::new)
        }))
        .await?;
    let mut client = AzookeyServiceClient::new(channel);
    // Distinct sentences of similar length so no result is served from the previous request.
    let sentences = [
        "ashitanokaigideshiryouwosetsumeishimasu",
        "senshuunoshucchounohoukokushowokakimasu",
        "kinounoyorunitomodachitoeigawomimashita",
        "raigetsunoyoteiwominnadesoudanshimasu",
        "kyounoyuuhanhakazokutosotodetabemasu",
        "atarashiipasokondeshigotowohajimemasu",
    ];
    let context = "お世話になっております。先日の件についてご連絡します。";
    let mut rows = Vec::new();
    for raw in sentences {
        client
            .clear_text(ClearTextRequest { preview_only: true })
            .await?;
        let mut keys = Vec::new();
        let mut reading = String::new();
        for ch in raw.chars() {
            let start = Instant::now();
            reading = client
                .append_text(AppendTextRequest {
                    text_to_append: ch.to_string(),
                    preview_only: true,
                })
                .await?
                .into_inner()
                .composing_text
                .ok_or("Missing reading")?
                .hiragana;
            keys.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        let start = Instant::now();
        let prediction = client
            .convert_text(ConvertTextRequest {
                reading: reading.clone(),
                raw_input: raw.into(),
                context: context.into(),
                right_context: String::new(),
                prediction_only: true,
                ..Default::default()
            })
            .await?
            .into_inner();
        let prediction_ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(prediction.composing_text.is_some());
        let start = Instant::now();
        let converted = client
            .convert_text(ConvertTextRequest {
                reading,
                raw_input: raw.into(),
                context: context.into(),
                right_context: String::new(),
                prediction_only: false,
                ..Default::default()
            })
            .await?
            .into_inner()
            .composing_text
            .ok_or("Missing candidates")?;
        let convert_ms = start.elapsed().as_secs_f64() * 1000.0;
        rows.push(json!({
            "raw": raw,
            "first_key_ms": keys[0],
            "max_key_ms": keys.iter().copied().fold(0.0, f64::max),
            "prediction_ms": prediction_ms,
            "convert_ms": convert_ms,
            "top": converted.suggestions.first().map(|s| s.text.clone()),
        }));
    }
    println!("{}", json!({ "rows": rows }));
    Ok(())
}
