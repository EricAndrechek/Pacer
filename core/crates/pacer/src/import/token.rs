//! Where the token of the API goes when it is taken over from the app.

use std::io;

use pacer_daemon::{TokenFile, fitting};
use pacer_import_mac::TokenPlace;
use pacer_ports::Secret;

pub struct InFile(pub TokenFile);

impl TokenPlace for InFile {
    fn read(&self) -> Result<Option<Secret>, String> {
        self.0.read()
    }

    fn takes(&self, token: &Secret) -> bool {
        fitting(token.expose()).is_ok()
    }

    fn put(&self, token: &Secret) -> io::Result<()> {
        self.0.write(token.expose())
    }
}
