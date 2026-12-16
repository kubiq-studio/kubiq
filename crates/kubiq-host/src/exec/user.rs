//! The `user` kind: the command unchanged, as the user Kubiq runs as. Identity paths.

use kubiq_proto::exec::{Channel, KindCapabilities, USER_KIND};

use super::{ExecKind, LaunchSpec, PathMap, Plan};

pub struct User;

impl ExecKind for User {
    fn kind(&self) -> &str {
        USER_KIND
    }

    fn label(&self) -> &str {
        "User"
    }

    fn capabilities(&self) -> KindCapabilities {
        KindCapabilities {
            pty: true,
            pipes: true,
            mapped_paths: false,
            interactive_auth: false,
        }
    }

    fn available(&self) -> Result<(), String> {
        Ok(())
    }

    fn plan(&self, spec: LaunchSpec, _channel: Channel) -> Result<Plan, String> {
        Ok(Plan {
            spec,
            paths: PathMap::identity(),
        })
    }
}
