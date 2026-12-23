//! Counts SQLx statements issued by an in-process handler in a dedicated test.
use std::future::Future;
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use tracing::{Instrument, Subscriber};
use tracing_subscriber::{
    Layer,
    layer::{Context, SubscriberExt},
    registry::LookupSpan,
};

static STATEMENTS: AtomicUsize = AtomicUsize::new(0);
struct CountStatements;
impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for CountStatements {
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query"
            && ctx.event_scope(event).is_some_and(|mut scope| {
                scope.any(|span| span.name() == "statement_probe")
            })
        {
            STATEMENTS.fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub fn install() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        tracing::subscriber::set_global_default(
            tracing_subscriber::registry().with(CountStatements),
        )
        .expect("statement probe owns the test binary subscriber");
    });
}

pub async fn count<F: Future>(future: F) -> (F::Output, usize) {
    install();
    let before = STATEMENTS.load(Ordering::SeqCst);
    let output = future
        .instrument(tracing::info_span!("statement_probe"))
        .await;
    (output, STATEMENTS.load(Ordering::SeqCst) - before)
}
