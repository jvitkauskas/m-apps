// SPDX-License-Identifier: MIT
//! Production upload stream state machine, independent of TCP/radio for host tests.
use crate::{
    import,
    json::Result,
    model,
    request::{Header, Request},
    storage::{Stage, Store},
};
pub enum Event {
    Waiting,
    Page,
    Favicon,
    Receiving { first: bool },
    Saved,
}
pub struct Connection {
    header: Header,
    request: Option<Request>,
    stage: Option<Stage>,
    name: [u8; 80],
}
impl Connection {
    pub const fn new() -> Self {
        Self {
            header: Header::new(),
            request: None,
            stage: None,
            name: [0; 80],
        }
    }
    pub fn active(&self) -> bool {
        self.request.is_some()
    }
    pub fn uploading(&self) -> bool {
        self.stage.is_some()
    }
    pub fn name(&self) -> &[u8] {
        model::text(&self.name)
    }
    pub fn feed(&mut self, s: &mut Store, mut data: &[u8], token: &[u8; 16]) -> Result<Event> {
        let mut first = false;
        while self.request.is_none() && !data.is_empty() {
            let complete = self.header.push(data[0])?;
            data = &data[1..];
            if complete {
                let request = self.header.parse(token)?;
                self.request = Some(request);
                match request {
                    Request::Page => return Ok(Event::Page),
                    Request::Favicon => return Ok(Event::Favicon),
                    Request::Upload { size, name } => {
                        self.name = name;
                        self.stage = Some(import::begin(s, size)?);
                        first = true;
                    }
                }
            }
        }
        if let Some(stage) = self.stage.as_mut() {
            if data.len() > (stage.capacity - stage.size) as usize {
                return Err("BAD BODY LENGTH");
            }
            stage.push(&mut s.volume, data)?;
            if stage.size == stage.capacity {
                import::finish(s, stage, model::text(&self.name))?;
                return Ok(Event::Saved);
            }
            return Ok(Event::Receiving { first });
        }
        Ok(Event::Waiting)
    }
}
