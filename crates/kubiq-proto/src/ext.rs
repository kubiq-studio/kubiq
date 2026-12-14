//! The extension envelope: an edition's own message, carried by [`Message::Ext`] (`D265`).
//!
//! An edition (Kubiq Studio) has a host half and an interface half, and the two talk through the
//! same bus as the base's own halves. The base does not name an edition's messages: it carries
//! them in one opaque envelope and routes it by the extension id. The edition keeps its own typed
//! enum, serialises it into [`ExtMessage::payload`] with [`ExtMessage::new`] and reads it back with
//! [`ExtMessage::decode`]. **The base never reads the payload.**
//!
//! The cost: a drift between an edition's two halves is a decode error at run time, not a build
//! error.
//!
//! [`Message::Ext`]: crate::messages::Message::Ext

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::ids::{PaneId, ProjectId};

/// One extension message, in either direction.
///
/// The host hands an inbound one to the host-side handler registered under [`Self::ext`]; a window
/// hands an inbound one to the interface-side receiver registered under the same id. A host-side
/// handler answers the window that asked, or every window: the address is its choice, as it is for
/// every family the base answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtMessage {
    /// The extension the message belongs to: an owner-prefixed id (`studio.pgadmin`). It is the
    /// only routing key the base reads besides the two ids below.
    pub ext: String,
    /// The project the message is about. A window sends it to the host that serves the project,
    /// and the host resolves the project's folder for the handler. `None`: the window's active
    /// host.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// The pane the message is about, if any. A window sends it to the host that owns the pane.
    #[serde(default)]
    pub pane_id: Option<PaneId>,
    /// The edition's own message, as JSON. Opaque to the base. `null` in a refusal.
    pub payload: serde_json::Value,
    /// Set by the base, never by an edition: the host did not hand the message to a handler, or
    /// the handler failed, and this sentence says why ([`Self::refusal`]). A host answers with a
    /// refusal when no handler is registered under the id, when the handler panics, and when it
    /// is a drone. A refusal is never answered.
    #[serde(default)]
    pub refused: Option<String>,
}

impl ExtMessage {
    /// An envelope for `ext`, its payload `body` serialised as JSON. No project and no pane: set
    /// the fields to route it.
    pub fn new(ext: impl Into<String>, body: &impl Serialize) -> Result<Self, String> {
        Ok(Self {
            ext: ext.into(),
            project_id: None,
            pane_id: None,
            payload: serde_json::to_value(body).map_err(|error| error.to_string())?,
            refused: None,
        })
    }

    /// The base's answer to a message it could not hand to a handler: the same extension, project
    /// and pane, no payload, and `reason` in [`Self::refused`].
    pub fn refusal(&self, reason: impl Into<String>) -> Self {
        Self {
            ext: self.ext.clone(),
            project_id: self.project_id,
            pane_id: self.pane_id,
            payload: serde_json::Value::Null,
            refused: Some(reason.into()),
        }
    }

    /// The same envelope, about `project`.
    pub fn for_project(mut self, project: ProjectId) -> Self {
        self.project_id = Some(project);
        self
    }

    /// The payload as the edition's own type. An error is a drift between the two halves.
    pub fn decode<T: DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_value(self.payload.clone()).map_err(|error| error.to_string())
    }

    /// An answer to this message: the same extension and the same project and pane, a new body.
    pub fn reply(&self, body: &impl Serialize) -> Result<Self, String> {
        Ok(Self {
            ext: self.ext.clone(),
            project_id: self.project_id,
            pane_id: self.pane_id,
            payload: serde_json::to_value(body).map_err(|error| error.to_string())?,
            refused: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::Message;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Body {
        Ping { n: u64, text: String },
    }

    /// The envelope crosses the socket framing unchanged, the payload included: the bus is
    /// MessagePack, and a JSON value inside it has to survive the trip.
    #[test]
    fn an_ext_message_round_trips_through_the_framing() {
        let body = Body::Ping {
            n: 7,
            text: "hi".into(),
        };
        let ext = ExtMessage::new("test.echo", &body)
            .unwrap()
            .for_project(ProjectId::generate());
        let bytes = crate::wire::encode(&Message::Ext(ext.clone())).unwrap();
        let back = crate::wire::decode(&bytes).unwrap();
        let Message::Ext(back) = back else {
            panic!("not an ext message: {back:?}");
        };
        assert_eq!(back, ext);
        assert_eq!(back.decode::<Body>().unwrap(), body);
        assert_eq!(Message::Ext(back).project_id(), ext.project_id);
    }

    #[test]
    fn a_refusal_round_trips_and_keeps_the_routing() {
        let ext = ExtMessage::new("test.echo", &1u32)
            .unwrap()
            .for_project(ProjectId::generate());
        let refusal = ext.refusal("no handler");
        let bytes = crate::wire::encode(&Message::Ext(refusal.clone())).unwrap();
        let Message::Ext(back) = crate::wire::decode(&bytes).unwrap() else {
            panic!("not an ext message");
        };
        assert_eq!(back, refusal);
        assert_eq!(back.refused.as_deref(), Some("no handler"));
        assert_eq!((back.ext, back.project_id), (ext.ext, ext.project_id));
    }

    #[test]
    fn a_payload_of_another_type_is_a_decode_error() {
        let ext = ExtMessage::new("test.echo", &"text").unwrap();
        assert!(ext.decode::<Body>().is_err());
    }
}
