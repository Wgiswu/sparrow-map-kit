//! Tauri `smk://` 自定义协议适配层。

use http::{Request, Response, StatusCode};
use smk_serve::{ProtoRequest, ProtoResponse, ProtocolRouter};

/// 将 Tauri URI 请求转换为 [`ProtoRequest`]。
#[must_use]
pub fn to_proto_request(req: &Request<Vec<u8>>) -> ProtoRequest {
    let uri = req.uri();
    ProtoRequest {
        method: req.method().clone(),
        path: uri.path().to_owned(),
        query: uri.query().map(ToOwned::to_owned),
        headers: req.headers().clone(),
    }
}

/// 将 [`ProtoResponse`] 转换为 Tauri HTTP 响应。
#[must_use]
pub fn to_http_response(resp: ProtoResponse) -> Response<Vec<u8>> {
    let mut builder = Response::builder().status(resp.status);
    if let Some(hdrs) = builder.headers_mut() {
        *hdrs = resp.headers;
    }
    builder.body(resp.body.to_vec()).unwrap_or_else(|_| {
        Response::builder()
            .status(StatusCode::INTERNAL_SERVER_ERROR)
            .body(Vec::new())
            .unwrap_or_default()
    })
}

/// 在独立异步任务中分发自定义协议请求。
pub fn handle_protocol_request(
    router: ProtocolRouter,
    request: Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    tauri::async_runtime::spawn(async move {
        let proto_req = to_proto_request(&request);
        let proto_resp = router.dispatch(proto_req).await;
        responder.respond(to_http_response(proto_resp));
    });
}
