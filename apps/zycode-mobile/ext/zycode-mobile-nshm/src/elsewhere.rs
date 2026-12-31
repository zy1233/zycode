//! Not a phone: a computer, to write and to test the app. It has no key store and nobody who can
//! confirm, so it keeps the keys in plain files and answers no approval.

use std::path::Path;
use std::sync::Arc;

use zycode_client::RemoteStore;
use zycode_client::phone::{Asking, NotConfirmed, Owner, Phone};

#[derive(Debug)]
struct Nobody;

impl Owner for Nobody {
    fn confirm(&self, _title: &str, _text: &str) -> Asking {
        Box::pin(async { Err(NotConfirmed::NoScreenLock) })
    }
}

pub fn phone() -> Result<Phone, String> {
    let Some(home) = std::env::var_os("ZYCODE_MOBILE_HOME") else {
        return Err("on a computer, this app needs a folder in ZYCODE_MOBILE_HOME".to_owned());
    };
    let store = RemoteStore::new(Path::new(&home));
    Ok(Phone::new(store, Arc::new(Nobody), "test phone"))
}
