//! Trello through the contract scenario. The parsers have their own test, `tasksrc_trello`.

use std::sync::Arc;

use kubiq_host::tasksrc::scenario::{Scenario, Script, run};
use kubiq_host::tasksrc::trello::{self, Trello};
use kubiq_host::tasksrc::{Binding, Identity, TaskProvider, refusal};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::providers::{Category, ItemWrite, NewItem, Refusal};
use kubiq_proto::tasksrc::{RemoteContainerId, RemoteItemId, Revision};
use serde_json::{Value, json};

const BOARD: &str = "/1/boards/b1";
const CARD: &str = "68b1a2c3d4e5f60718293a41";
const ALL: &str = "list=true&members=true&checklists=all&actions=commentCard&actions_limit=1000";
const WAS: &str = "2026-12-20T10:00:00.000Z";
const IS: &str = "2026-12-22T09:00:00.000Z";

fn script() -> Script {
    Script::new(
        "https://api.trello.com",
        "OAuth oauth_consumer_key=\"key\", oauth_token=\"secret\"",
    )
}

fn provider(script: &Script) -> Trello {
    Trello::with_wire(Arc::new(script.clone()))
}

fn who() -> Identity {
    Identity {
        provider: ProviderId::Trello,
        instance: None,
        account: "ada".into(),
        token: Some("key:secret".into()),
        pin: None,
    }
}

fn binding() -> Binding {
    Binding::new(
        trello::ID,
        ConnectionId::generate(),
        RemoteContainerId::new("b1"),
    )
}

fn lists() -> Value {
    json!([
        { "id": "l1", "name": "To do", "closed": false, "pos": 1 },
        { "id": "l2", "name": "Doing", "closed": false, "pos": 2 },
        { "id": "l3", "name": "Done", "closed": false, "pos": 3 }
    ])
}

fn card(id: &str, list: &str, at: &str) -> Value {
    let name = if list == "l2" { "Doing" } else { "To do" };
    json!({
        "id": id, "idShort": 41, "idBoard": "b1", "idList": list, "name": "Retry", "desc": "It fails.",
        "shortUrl": "https://trello.com/c/Ab12Cd34", "dateLastActivity": at, "due": null,
        "dueComplete": false,
        "labels": [{ "id": "x1", "name": "bug" }, { "id": "x9", "name": "", "color": "red" }],
        "members": [{ "id": "m1", "username": "ada", "fullName": "Ada Lovelace" }],
        "badges": { "checkItems": 0, "checkItemsChecked": 0 },
        "list": { "id": list, "name": name }, "checklists": [], "actions": []
    })
}

fn with(mut value: Value, key: &str, field: Value) -> Value {
    value[key] = field;
    value
}

#[test]
fn trello_passes_the_scenario() {
    let script = script();
    let path = format!("/1/cards/{CARD}");
    let open = format!("{path}?{ALL}");
    let seen = format!("{path}?members=true");
    let was = card(CARD, "l1", WAS);
    let is = card(CARD, "l2", IS);
    let board = json!([
        was.clone(),
        with(card("c2", "l1", WAS), "members", json!([])),
        with(
            card("c3", "l1", WAS),
            "members",
            json!([{ "id": "m2", "username": "chen", "fullName": "Chen" }])
        ),
        card("c4", "l3", WAS),
    ]);
    for _ in 0..2 {
        script.get(&format!("{BOARD}/lists"), lists()).get(
            &format!("{BOARD}/cards/visible?members=true"),
            board.clone(),
        );
    }
    let said = json!({ "id": "a1", "type": "commentCard", "date": IS,
        "data": { "text": "Looking & more" }, "memberCreator": { "fullName": "Ada" } });
    let step = json!([{ "id": "k1", "pos": 1, "checkItems": [
        { "id": "i1", "name": "Write a test", "state": "incomplete", "pos": 1 }] }]);
    script
        // The number of a card is a number of its board.
        .get(&format!("{BOARD}/cards/41?{ALL}"), was.clone())
        .get(&seen, was)
        .on("PUT", &path, json!("idList=l2"), is.clone())
        .get(&open, is.clone())
        // The conflict: a read, and no write after it.
        .get(&seen, is.clone())
        .on(
            "POST",
            &format!("{path}/actions/comments"),
            json!("text=Looking%20%26%20more"),
            said.clone(),
        )
        .get(&open, with(is.clone(), "actions", json!([said])))
        .get(&format!("{path}/checklists"), json!([]))
        .on(
            "POST",
            "/1/checklists",
            json!(format!("idCard={CARD}&name=Checklist")),
            json!({ "id": "k1" }),
        )
        .on(
            "POST",
            "/1/checklists/k1/checkItems",
            json!("name=Write%20a%20test"),
            json!({ "id": "i1" }),
        )
        .get(&open, with(is, "checklists", step));
    run(&Scenario {
        provider: &provider(&script),
        who: &who(),
        binding: &binding(),
        item: RemoteItemId::new(CARD),
        state: "l2",
        comment: "Looking & more",
        step: "Write a test",
        pull: None,
    });
    script.done();
}

#[test]
fn a_description_has_the_categories_and_the_members() {
    let script = script();
    script
        .get(&format!("{BOARD}/lists"), lists())
        .get(
            &format!("{BOARD}/labels"),
            json!([{ "id": "x1", "name": "bug" }]),
        )
        .get(
            &format!("{BOARD}/members"),
            json!([{ "id": "m1", "username": "ada", "fullName": "Ada Lovelace" }]),
        );
    let held = provider(&script)
        .describe(&who(), &binding())
        .expect("a description");
    script.done();
    let categories: Vec<_> = held.states.iter().map(|state| state.category).collect();
    assert_eq!(
        categories,
        [Category::Proposed, Category::Active, Category::Done]
    );
    assert_eq!(
        (held.people[0].id.as_str(), held.people[0].me),
        ("m1", true)
    );
}

/// A label with no name is not on the item, so a change of the labels must not drop it.
#[test]
fn a_change_of_the_labels_keeps_the_one_with_no_name() {
    let script = script();
    let path = format!("/1/cards/{CARD}");
    let seen = format!("{path}?members=true");
    let labels = json!([{ "id": "x1", "name": "bug" }, { "id": "x2", "name": "web" }]);
    script
        .get(&seen, card(CARD, "l1", WAS))
        .get(&format!("{BOARD}/labels"), labels.clone())
        .on("PUT", &path, json!("idLabels=x2%2Cx9"), json!({}))
        .get(&format!("{path}?{ALL}"), card(CARD, "l1", IS))
        .get(&seen, card(CARD, "l1", WAS))
        .get(&format!("{BOARD}/labels"), labels);
    let provider = provider(&script);
    let write = |names: &[&str]| {
        let names = names.iter().map(|name| name.to_string()).collect();
        provider.write(
            &who(),
            &binding(),
            &RemoteItemId::new(CARD),
            &ItemWrite::Labels(names),
            &Revision::new(WAS),
        )
    };
    write(&["web"]).expect("the labels");
    let refused = write(&["nothing"]).expect_err("no such label");
    assert!(matches!(refusal(&refused), Refusal::Other(_)));
    script.done();
}

#[test]
fn an_address_names_a_card_and_another_board_is_refused() {
    let script = script();
    let provider = provider(&script);
    let find = |text: &str| {
        provider
            .find(&who(), &binding(), text)
            .map(|id| id.to_string())
    };
    assert_eq!(
        find("https://trello.com/c/Ab12Cd34/41-retry").as_deref(),
        Some("Ab12Cd34")
    );
    assert_eq!(find("#41").as_deref(), Some("41"));
    assert_eq!(find("https://trello.com/b/Ab12Cd34"), None);
    assert_eq!(find("retry"), None);

    script.get(
        &format!("/1/cards/Ab12Cd34?{ALL}"),
        with(card(CARD, "l1", WAS), "idBoard", json!("b2")),
    );
    let refused = provider
        .open(&who(), &binding(), &RemoteItemId::new("Ab12Cd34"))
        .expect_err("another board");
    assert!(matches!(refusal(&refused), Refusal::Missing(_)));
    script.done();
}

/// Chen took the card after the user looked at it.
#[test]
fn a_card_that_changed_is_not_taken() {
    let script = script();
    script.get(
        &format!("/1/cards/{CARD}?members=true"),
        card(CARD, "l1", IS),
    );
    let refused = provider(&script)
        .write(
            &who(),
            &binding(),
            &RemoteItemId::new(CARD),
            &ItemWrite::AssignMe,
            &Revision::new(WAS),
        )
        .expect_err("a conflict");
    assert!(matches!(refusal(&refused), Refusal::Conflict(_)));
    script.done();
}

/// The card is there, whatever the read after it says.
#[test]
fn a_made_card_is_not_lost_when_it_is_not_read_again() {
    let script = script();
    script
        .get(&format!("{BOARD}/lists"), lists())
        .on(
            "POST",
            "/1/cards",
            json!("idList=l1&name=New&desc="),
            card(CARD, "l1", IS),
        )
        .refuse(
            "GET",
            &format!("/1/cards/{CARD}?{ALL}"),
            Value::Null,
            503,
            json!("busy"),
        );
    let new = NewItem {
        title: "New".into(),
        ..NewItem::default()
    };
    let made = provider(&script)
        .make(&who(), &binding(), &new)
        .expect("the card");
    assert_eq!(made.id.as_str(), CARD);
    script.done();
}

#[test]
fn a_new_card_goes_to_the_first_list_that_is_not_started() {
    let script = script();
    script
        .get(&format!("{BOARD}/lists"), lists())
        .get(
            "/1/members/me?fields=id,username,fullName",
            json!({ "id": "m1", "username": "ada", "fullName": "Ada" }),
        )
        .on(
            "POST",
            "/1/cards",
            json!("idList=l1&name=New&desc=&idMembers=m1"),
            json!({ "id": CARD }),
        )
        .get(&format!("/1/cards/{CARD}?{ALL}"), card(CARD, "l1", IS));
    let new = NewItem {
        title: "New".into(),
        assign_me: true,
        ..NewItem::default()
    };
    provider(&script)
        .make(&who(), &binding(), &new)
        .expect("a card");
    script.done();
}

/// A pass reads cards one by one. Each one names its members with the ids of the sign-in, and a
/// card that is not on this board any more is gone.
#[test]
fn a_fetched_card_is_of_this_board_and_names_its_members() {
    let script = script();
    let ids = ["c1", "c2", "c3"].map(RemoteItemId::new);
    let read = |id: &str, card: Value| {
        script.get(&format!("/1/cards/{id}?members=true"), card);
    };
    read("c1", card("c1", "l1", WAS));
    read("c2", with(card("c2", "l1", WAS), "closed", json!(true)));
    read("c3", with(card("c3", "l1", WAS), "idBoard", json!("b2")));
    script.get(
        "/1/members/me?fields=id,username,fullName",
        json!({ "id": "m1", "username": "ada", "fullName": "Ada Lovelace" }),
    );
    let provider = provider(&script);
    let items = provider.fetch(&who(), &binding(), &ids).expect("the cards");
    let me = provider.whoami(&who()).expect("me");
    script.done();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id.as_str(), "c1");
    assert_eq!(items[0].assignees, ["Ada Lovelace"]);
    assert!(items[0].facts.people_read);
    assert_eq!(items[0].facts.people[0].id, me.id);
}

/// Trello says 401 for a board that a member can only read. A new sign-in does not help there.
#[test]
fn a_401_for_a_permission_is_a_denial() {
    let script = script();
    for note in ["unauthorized card permission requested", "invalid token"] {
        script.refuse(
            "GET",
            &format!("{BOARD}/lists"),
            Value::Null,
            401,
            json!(note),
        );
    }
    let provider = provider(&script);
    let ask = || refusal(&provider.lanes(&who(), &binding()).expect_err("a refusal"));
    assert!(matches!(ask(), Refusal::Denied(_)));
    assert!(matches!(ask(), Refusal::Auth(_)));
}
