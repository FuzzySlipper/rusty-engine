//! How much debris there is in the game as a whole, as a live-debug command:
//! to see what suits it while it runs.
use super::*;

const COMMAND: &str = "engine.debris";

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    /// Answers `engine.debris` and `engine.debris SHARE MOST`; none for any
    /// other command.
    pub(super) fn execute_debris_debug(&mut self, command: &str) -> Option<ProductHostDebugResult> {
        let mut words = command.split_whitespace();
        if words.next() != Some(COMMAND) {
            return None;
        }
        match words.collect::<Vec<_>>()[..] {
            [] => {}
            [share, most] => {
                let (Ok(share), Ok(most)) = (share.parse(), most.parse()) else {
                    return Some(usage());
                };
                self.services
                    .set_debris(NativeVoxelDebrisSettings { share, most });
            }
            _ => return Some(usage()),
        }
        let (settings, there) = self.services.debris();
        let answer = serde_json::json!({
            "share": settings.share,
            "most": settings.most,
            "there": there,
        });
        Some(ProductHostDebugResult::new(true, answer.to_string()))
    }
}

fn usage() -> ProductHostDebugResult {
    let usage = format!("Usage: {COMMAND} [SHARE MOST], such as {COMMAND} 0.5 2000");
    ProductHostDebugResult::new(false, usage)
}
