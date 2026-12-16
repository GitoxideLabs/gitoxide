use gix_error::Result;
use std::{collections::HashSet, io::Write, str::FromStr};

use gix_error::bail;

use bstr::{BStr, BString, ByteVec};
use gix_packetline::blocking_io::{StreamingPeekableIter, Writer, encode};

use crate::driver::{
    process,
    process::{Capabilities, Client, PacketlineReader},
};

/// Protocol implementation
impl Client {
    /// Given a spawned `process` as created from `cmd`, use the 'long-running-process' protocol to send `welcome-prefix` and supported
    /// `versions`, along with the `desired_capabilities`, and perform the handshake to negotiate a version to use along with
    /// obtaining supported capabilities, which may be a sub-set of the desired capabilities.
    /// If negotiation fails, terminate and reap the child before returning the error.
    pub fn handshake(
        mut process: std::process::Child,
        welcome_prefix: &str,
        versions: &[usize],
        desired_capabilities: &[&str],
    ) -> Result<Self> {
        let mut out = Writer::new(process.stdin.take().expect("configured stdin when spawning"));
        let mut input = StreamingPeekableIter::new(
            process.stdout.take().expect("configured stdout when spawning"),
            &[gix_packetline::PacketLineRef::Flush],
            false, /* packet tracing */
        );
        let (version, capabilities) =
            Self::negotiate(&mut input, &mut out, welcome_prefix, versions, desired_capabilities)
                .inspect_err(|_| terminate(&mut process))?;
        Ok(Client {
            child: process,
            failed: false,
            out: input,
            input: out,
            capabilities,
            aborted_capabilities: Capabilities::new(),
            version,
        })
    }

    fn negotiate(
        input: &mut StreamingPeekableIter<std::process::ChildStdout>,
        out: &mut Writer<std::process::ChildStdin>,
        welcome_prefix: &str,
        versions: &[usize],
        desired_capabilities: &[&str],
    ) -> Result<(usize, Capabilities)> {
        use gix_error::{ResultExt, message};

        out.write_all(format!("{welcome_prefix}-client").as_bytes())
            .or_raise(|| message("Failed to read or write to the process"))?;
        for version in versions {
            out.write_all(format!("version={version}").as_bytes())
                .or_raise(|| message("Failed to read or write to the process"))?;
        }
        encode::flush_to_write(out.inner_mut()).or_raise(|| message("Failed to read or write to the process"))?;
        out.flush()
            .or_raise(|| message("Failed to read or write to the process"))?;

        let mut read = input.as_read();
        let mut buf = String::new();
        read.read_line_to_string(&mut buf)
            .or_raise(|| message("Failed to read or write to the process"))?;
        if buf
            .strip_prefix(welcome_prefix)
            .is_none_or(|rest| rest.trim_end() != "-server")
        {
            bail!("Wanted '{welcome_prefix}-server, got  '{buf}'".corrupted());
        }

        buf.clear();
        read.read_line_to_string(&mut buf)
            .or_raise(|| message("Failed to read or write to the process"))?;
        let chosen_version = match buf
            .strip_prefix("version=")
            .and_then(|version| usize::from_str(version.trim_end()).ok())
        {
            Some(version) => version,
            None => {
                bail!("Needed 'version=<integer>', got  '{buf}'".corrupted());
            }
        };

        if !versions.contains(&chosen_version) {
            bail!(
                "Server offered {chosen_version}, we only support  '{}'".corrupted(),
                versions.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
            );
        }

        if read
            .read_line_to_string(&mut buf)
            .or_raise(|| message("Failed to read or write to the process"))?
            != 0
        {
            bail!("expected flush packet, got '{buf}'".corrupted());
        }
        for capability in desired_capabilities {
            out.write_all(format!("capability={capability}").as_bytes())
                .or_raise(|| message("Failed to read or write to the process"))?;
        }
        encode::flush_to_write(out.inner_mut()).or_raise(|| message("Failed to read or write to the process"))?;
        out.flush()
            .or_raise(|| message("Failed to read or write to the process"))?;

        read.reset_with(&[gix_packetline::PacketLineRef::Flush]);
        let mut capabilities = HashSet::new();
        loop {
            buf.clear();
            let num_read = read
                .read_line_to_string(&mut buf)
                .or_raise(|| message("Failed to read or write to the process"))?;
            if num_read == 0 {
                break;
            }
            match buf.strip_prefix("capability=") {
                Some(cap) => {
                    let cap = cap.trim_end();
                    if !desired_capabilities.contains(&cap) {
                        bail!(
                            "The server sent the '{cap}' capability which isn't among the ones we desire can support"
                                .corrupted()
                        );
                    }
                    capabilities.insert(cap.to_owned());
                }
                None => continue,
            }
        }

        Ok((chosen_version, capabilities))
    }

    /// Invoke `command` and send all `meta` data before sending all `content` in full.
    pub fn invoke(
        &mut self,
        command: &str,
        meta: &mut dyn Iterator<Item = (&str, BString)>,
        content: &mut dyn std::io::Read,
    ) -> Result<process::Status> {
        use gix_error::{ResultExt, message};

        self.send_command_and_meta(command, meta)?;
        std::io::copy(content, &mut self.input).or_raise(|| message("Failed to read or write to the process"))?;
        encode::flush_to_write(self.input.inner_mut())
            .or_raise(|| message("Failed to read or write to the process"))?;
        self.input
            .flush()
            .or_raise(|| message("Failed to read or write to the process"))?;
        self.read_status()
            .or_raise(|| message("Failed to read or write to the process"))
    }

    /// Invoke `command` while passing `meta` data, but don't send any content, and return their status.
    /// Call `inspect_line` for each line that we see as command response.
    ///
    /// This is for commands that don't expect a content stream.
    pub fn invoke_without_content<'a>(
        &mut self,
        command: &str,
        meta: &mut dyn Iterator<Item = (&'a str, BString)>,
        inspect_line: &mut dyn FnMut(&BStr),
    ) -> Result<process::Status> {
        use gix_error::{ResultExt, message};

        self.send_command_and_meta(command, meta)?;
        while let Some(data) = self.out.read_line() {
            let line = data
                .or_raise(|| message("Failed to read from the process"))?
                .or_raise(|| message("Failed to decode a packet line from the process"))?;
            if let Some(line) = line.as_text() {
                inspect_line(line.as_bstr());
            }
        }
        self.out.reset_with(&[gix_packetline::PacketLineRef::Flush]);
        let status = self
            .read_status()
            .or_raise(|| message("Failed to read or write to the process"))?;
        Ok(status)
    }

    /// Return a `Read` implementation that reads the server process output until the next flush package, and validates
    /// the status. If the status indicates failure, the last read will also fail. A protocol read failure stops the child.
    pub fn as_read(&mut self) -> impl std::io::Read + '_ {
        self.out.reset_with(&[gix_packetline::PacketLineRef::Flush]);
        ReadProcessOutputAndStatus {
            inner: self.out.as_read(),
            child: &mut self.child,
            failed: &mut self.failed,
        }
    }

    /// Read a `status=` line from the process output until it is exhausted.
    /// Note that the last sent status line wins and no status line means that the `Previous` still counts.
    pub fn read_status(&mut self) -> std::io::Result<process::Status> {
        read_status(&mut self.out.as_read())
    }
}

impl Client {
    fn send_command_and_meta(&mut self, command: &str, meta: &mut dyn Iterator<Item = (&str, BString)>) -> Result {
        use gix_error::{ResultExt, message};

        self.input
            .write_all(format!("command={command}").as_bytes())
            .or_raise(|| message("Failed to read or write to the process"))?;
        let mut buf = BString::default();
        for (key, value) in meta {
            buf.clear();
            buf.push_str(key);
            buf.push(b'=');
            buf.push_str(&value);
            self.input
                .write_all(&buf)
                .or_raise(|| message("Failed to read or write to the process"))?;
        }
        encode::flush_to_write(self.input.inner_mut())
            .or_raise(|| message("Failed to read or write to the process"))?;
        Ok(())
    }
}

fn read_status(read: &mut PacketlineReader<'_>) -> std::io::Result<process::Status> {
    let mut status = process::Status::Previous;
    let mut buf = String::new();
    let mut count = 0;
    loop {
        buf.clear();
        let num_read = read.read_line_to_string(&mut buf)?;
        if num_read == 0 {
            break;
        }
        if let Some(name) = buf.strip_prefix("status=") {
            status = process::Status::Named(name.trim_end().into());
        }
        count += 1;
    }
    if count > 0 && matches!(status, process::Status::Previous) {
        status = process::Status::Unset;
    }
    read.reset_with(&[gix_packetline::PacketLineRef::Flush]);
    Ok(status)
}

struct ReadProcessOutputAndStatus<'a> {
    inner: PacketlineReader<'a>,
    child: &'a mut std::process::Child,
    failed: &'a mut bool,
}

impl std::io::Read for ReadProcessOutputAndStatus<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut stop_on_protocol_error = |err: &std::io::Error| {
            if err.kind() != std::io::ErrorKind::Interrupted && !*self.failed {
                *self.failed = true;
                terminate(self.child);
            }
        };
        let num_read = self.inner.read(buf).inspect_err(&mut stop_on_protocol_error)?;
        if num_read == 0 {
            self.inner.reset_with(&[gix_packetline::PacketLineRef::Flush]);
            let status = read_status(&mut self.inner).inspect_err(stop_on_protocol_error)?;
            if status.is_success() {
                Ok(0)
            } else {
                Err(std::io::Error::other(format!(
                    "Process indicated error after reading: {}",
                    status.message().unwrap_or_default()
                )))
            }
        } else {
            Ok(num_read)
        }
    }
}

fn terminate(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Access
impl Client {
    /// Return `true` if the reader from [`Self::as_read()`] encountered a non-`Interrupted` error
    /// while reading the response body or trailing status.
    ///
    /// Discard a failed client: the packet stream may be out of sync, and the reader already
    /// attempted to kill and reap the child. Report the original read error rather than waiting
    /// for a shutdown status. Start a fresh process for new requests, but not for results delayed
    /// by the old process, which only that process could supply.
    ///
    /// A well-formed failure status does not set this flag, and `false` does not prove the child is still running.
    pub(in crate::driver) fn has_failed(&self) -> bool {
        self.failed
    }

    /// Return the list of capabilities reported by the serving process.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// Return the mutable list of capabilities reported by the serving process.
    pub fn capabilities_mut(&mut self) -> &mut Capabilities {
        &mut self.capabilities
    }

    /// Disable `capability` for this process after it replies with `status=abort`, leaving other capabilities usable.
    ///
    /// Only record an abort for an active capability, so later requests can distinguish an aborted capability
    /// from one the process never negotiated.
    pub(in crate::driver) fn abort_capability(&mut self, capability: &str) {
        if let Some(capability) = self.capabilities.take(capability) {
            self.aborted_capabilities.insert(capability);
        }
    }

    pub(in crate::driver) fn capability_was_aborted(&self, capability: &str) -> bool {
        self.aborted_capabilities.contains(capability)
    }

    /// Return the negotiated version of the protocol.
    ///
    /// Note that it is the highest one that both the client and the server support.
    pub fn version(&self) -> usize {
        self.version
    }
}

/// Lifecycle
impl Client {
    /// Return the child handle of the running process.
    ///
    /// Note that this will naturally close input and output handles, which is a signal for the child process to shutdown.
    pub fn into_child(self) -> std::process::Child {
        self.child
    }
}
