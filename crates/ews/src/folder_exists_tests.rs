// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A folder to be made that the server has already (#2797), against the strict stand-in: the
//! folder list is read from its start, once, in a run that reads it anyway, and nothing is made.

use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{ChangeOutcome, EwsMailRequest, EwsMailResult, EwsScope, FolderChange};

use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn run(standin: &StandIn, request: EwsMailRequest) -> EwsMailResult {
    standin.state().requests.clear();
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let request = EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), ..request };
    let mut all = EwsMailResult::default();
    block_on(sync_mail(&client, standin, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece| all.absorb(piece))).unwrap();
    all
}

fn lists(standin: &StandIn) -> usize {
    standin.state().requests.iter().filter(|r| r.operation == "SyncFolderHierarchy").count()
}

fn create(name: &str) -> Vec<FolderChange> {
    vec![FolderChange::Create { folder: 5, name: name.into(), parent: String::new(), parent_folder: None }]
}

#[test]
fn a_folder_that_is_there_already_has_the_list_read_from_its_start_where_it_is_read_anyway() {
    let standin = StandIn::new();
    let there = standin.state().add_folder("Archive");
    let hierarchy = run(&standin, EwsMailRequest { list_folders: true, ..Default::default() }).hierarchy;
    let folders = standin.state().folders.len();

    let full = run(&standin, EwsMailRequest { list_folders: true, hierarchy: hierarchy.clone(), changes: create("Archive"), ..Default::default() });
    assert!(matches!(full.changes[0].outcome, ChangeOutcome::Refused { .. }));
    let deltas = full.folders.unwrap();
    assert!(deltas.afresh && deltas.changed.iter().any(|f| f.id == there), "{deltas:?}");
    assert_eq!(lists(&standin), 1, "in place of the delta, not besides it");

    // A light look, or a run that only takes changes up, reads no list for it.
    for push_only in [false, true] {
        let scope = EwsScope::Light { also: Vec::new() };
        let light = run(&standin, EwsMailRequest { scope, push_only, changes: create("Archive"), ..Default::default() });
        assert!(matches!(light.changes[0].outcome, ChangeOutcome::Refused { .. }));
        assert!(light.folders.is_none() && lists(&standin) == 0);
    }
    assert_eq!(standin.state().folders.len(), folders, "nothing was made");

    // A folder that is made goes on from the list's state, as before.
    let made = run(&standin, EwsMailRequest { list_folders: true, hierarchy, changes: create("Plans"), ..Default::default() });
    assert!(matches!(made.changes[0].outcome, ChangeOutcome::Done { .. }) && !made.folders.unwrap().afresh);
}

#[test]
fn an_online_archives_folder_list_is_read_as_before() {
    let standin = StandIn::new();
    {
        let mut state = standin.state();
        state.add_archive(true);
        state.add_own_folder("", "Plans", "archivemsgfolderroot");
    }
    let of_archive = EwsMailRequest { archive: true, list_folders: true, ..Default::default() };
    let hierarchy = run(&standin, of_archive.clone()).hierarchy;
    let again = run(&standin, EwsMailRequest { hierarchy, changes: create("Plans"), ..of_archive });
    assert!(matches!(again.changes[0].outcome, ChangeOutcome::Refused { .. }) && !again.folders.unwrap().afresh);
}
