use super::model::{BrowseTarget, Continuation, YtmPage, YtmShelfStatus};
use super::session::Session;
use crate::core::types::RequestId;
use crossbeam_channel::{Receiver, Sender, bounded};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageKey {
    pub request_id: RequestId,
    pub session_generation: u64,
    pub target: BrowseTarget,
    pub page_key: u64,
}

pub struct CatalogRequest {
    pub key: PageKey,
    pub continuation: Option<Continuation>,
    pub session: Session,
}

pub struct CatalogResponse {
    pub key: PageKey,
    pub result: Result<YtmPage, YtmShelfStatus>,
}

pub fn spawn() -> (Sender<CatalogRequest>, Receiver<CatalogResponse>) {
    let (tx, requests) = bounded::<CatalogRequest>(16);
    let (responses, rx) = bounded(16);
    std::thread::Builder::new()
        .name("ytm-catalog".into())
        .spawn(move || {
            let agent = super::innertube::agent();
            while let Ok(request) = requests.recv() {
                let result = request.session.page(
                    &agent,
                    &request.key.target,
                    request.continuation.as_ref(),
                );
                if responses
                    .send(CatalogResponse {
                        key: request.key,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .expect("Не удалось запустить поток каталога");
    (tx, rx)
}
