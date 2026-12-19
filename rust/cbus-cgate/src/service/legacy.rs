//! Additional command handlers registered by the native CGateManager.
use super::*;

pub(super) fn minimum(verb: &str) -> Option<CgateAccessLevel> {
    use CgateAccessLevel::*;
    Some(match verb {
        "CI" => Operate,
        "DEBUG" | "STORE" => Program,
        "TEST_RESPONSE" => Debug,
        "SAVE_TO_NVM" => Clipsal,
        _ => return Option::None,
    })
}

fn syntax(tag: &str) -> Response {
    err(tag, 400, "400 Syntax Error.")
}
fn invalid(tag: &str) -> Response {
    err(tag, 401, "401 Bad object or device ID.")
}

impl Service {
    pub(super) async fn legacy_command(
        self: &Arc<Self>,
        client: &ClientState,
        tag: &str,
        verb: &str,
        words: &[&str],
    ) -> Response {
        if verb == "CI" {
            return self.ci(client, tag, words).await;
        }
        let Some(&address) = words.get(1) else {
            return syntax(tag);
        };
        match verb {
            "DEBUG" => self.debug_object(tag, address).await,
            "TEST_RESPONSE" => {
                let [_, _, frame] = words else {
                    return syntax(tag);
                };
                if !self.bound_network(address) {
                    return invalid(tag);
                }
                // Keep synthetic observations out of the PCI transaction/ACK stream.
                if frame.len() > 512 || !frame.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return syntax(tag);
                }
                let wire = format!("{frame}\r\n");
                let (packet, used) =
                    cbus_protocol::decode::decode_packet(wire.as_bytes(), true, true, true);
                let Some(cbus_protocol::packet::Packet::PointToMultipoint { meta, sals, .. }) =
                    packet
                else {
                    return syntax(tag);
                };
                if used != wire.len() {
                    return syntax(tag);
                }
                for sal in sals {
                    if let Some(event) = cbus_transport::pci::sal_event(sal, meta.source_address) {
                        self.observe(&event).await;
                    }
                }
                err(tag, 200, "200 OK.")
            }
            "SAVE_TO_NVM" if words.len() == 2 => self.write_unit(tag, address, None).await,
            "STORE" => {
                let [_, _, start, values @ ..] = words else {
                    return syntax(tag);
                };
                if !(1..=8).contains(&values.len()) {
                    return syntax(tag);
                }
                let Ok(offset) = start
                    .strip_prefix('$')
                    .map_or_else(|| start.parse::<i32>(), |s| i32::from_str_radix(s, 16))
                else {
                    return syntax(tag);
                };
                if !(0..=256 - values.len() as i32).contains(&offset) {
                    return err(tag, 405, "405 Parameter out of range.");
                }
                // nN retains radix 16 for subsequent bytes after a dollar prefix.
                let mut radix = 10;
                let mut bytes = Vec::new();
                for value in values {
                    let token = if let Some(hex) = value.strip_prefix('$') {
                        radix = 16;
                        hex
                    } else {
                        value
                    };
                    let Ok(byte) = u8::from_str_radix(token, radix) else {
                        return syntax(tag);
                    };
                    bytes.push(byte);
                }
                self.write_unit(tag, address, Some((offset as u8, &bytes)))
                    .await
            }
            _ => syntax(tag),
        }
    }

    async fn debug_object(&self, tag: &str, address: &str) -> Response {
        let model = self.model.lock().await;
        let project = model.projects.get(&self.project);
        if let Some(net) = self
            .addressed_network(address)
            .and_then(|id| project?.networks.get(&id))
        {
            let path = format!("//{}/{}", self.project, net.address);
            return Response {
                tag: tag.into(),
                status: 300,
                lines: vec![
                    format!("Network: {}", net.address),
                    format!(
                        "Current Time: {}",
                        chrono::Local::now().format("%H:%M:%S %d-%m-%Y")
                    ),
                    format!("{path} state={}", network_state_label(net.state)),
                    format!("{path} units={}", net.physical.len()),
                ],
                final_text: format!("300 {path} retries={}", net.retries),
            };
        }
        if model.unit_anywhere(address)
            || address == format!("//{}", self.project)
            || self.addressed_group(address).is_some_and(|(n, a, g)| {
                project
                    .and_then(|p| p.networks.get(&n))
                    .is_some_and(|net| net.levels.contains_key(&(a, g)))
            })
        {
            err(tag, 408, "408 Operation failed: Object is not debuggable.")
        } else {
            err(tag, 408, "408 Operation failed: Object does not exist.")
        }
    }

    async fn write_unit(&self, tag: &str, address: &str, store: Option<(u8, &[u8])>) -> Response {
        let _command = self.commands.lock().await;
        let (generation, pci) = self.current_pci_epoch().await;
        let Some((project, network, unit)) = Server::split_unit(address) else {
            return invalid(tag);
        };
        let target = format!("//{project}/{network}/p/{unit}");
        if project != self.project || !address.eq_ignore_ascii_case(&target) {
            return invalid(tag);
        }
        let oid = {
            let mut model = self.model.lock().await;
            if store.is_some() && !Self::recall_write_enabled(&model) {
                return err(tag, 420, "420 Access denied.");
            }
            if model
                .locks
                .values()
                .any(|path| self.addressed_network(path) == Some(network))
            {
                return err(tag, 409, "409 Network locked for programming.");
            }
            let Some(net) = model
                .projects
                .get(&project)
                .and_then(|p| p.networks.get(&network))
            else {
                return invalid(tag);
            };
            let Some(device) = net.physical.get(&unit).or_else(|| net.units.get(&unit)) else {
                return err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (No such address)"),
                );
            };
            if !device.serial_alternates.is_empty() {
                return err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target}(Address is not unique)"),
                );
            }
            if !matches!(net.state, NetworkState::Open | NetworkState::Ok) {
                return err(tag, 521, "521 Unit unavailable.");
            }
            let oid = device.oid.clone();
            let kind = device.unit_type.clone();
            if store.is_none()
                && !model
                    .spec_for(&kind)
                    .is_some_and(|s| unitspec::requires_nvm_commit(&s))
            {
                return err(
                    tag,
                    401,
                    &format!("401 Bad object or device ID: {target} (Unsupported unit type.)"),
                );
            }
            oid
        };
        let Ok(route) = self.route_to_network(network).await else {
            return invalid(tag);
        };
        let result = if let Some((offset, data)) = store {
            pci.store_native(&route, unit, offset, data).await
        } else if route.is_empty() {
            pci.save_to_nvm(unit).await
        } else {
            pci.save_to_nvm_routed(&route, unit).await
        };
        let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
            return err(tag, 522, "522 Unit error: Connection changed.");
        };
        match result {
            Ok(()) if store.is_some() => {
                let mut row = target.clone();
                if self.startup_change_ports.ccp_display_oids && !oid.is_empty() {
                    row.push_str(" #OID=");
                    row.push_str(&oid);
                }
                self.publish_config_change(row);
                err(tag, 200, &format!("200 OK: {target}"))
            }
            Ok(()) => err(tag, 200, "200 OK."),
            Err(e) if store.is_some() => {
                let reason = if e.to_string() == "unit rejected programming selector" {
                    "Negative Acknowledge response received"
                } else {
                    "No response received"
                };
                err(tag, 522, &format!("522 Unit error: {target}: {reason}"))
            }
            Err(e) if e.to_string().contains("busy saving") => {
                err(tag, 522, "522 Unit error: The device is busy.")
            }
            Err(e) => {
                let message = e.to_string();
                if let Some(code) = message.strip_prefix("Save-to-NVM POLL returned status 0x") {
                    return err(tag,524,&format!("524 An unexpected status code is returned from POLL command. Status code: {code}"));
                }
                if let Some(code) = message.strip_prefix("Save-to-NVM EXECUTE returned status 0x") {
                    return err(tag,524,&format!("524 An unexpected status code is returned from EXECUTE command.Status code={code}"));
                }
                err(tag, 524, "524 Received an unexpected CAL response.")
            }
        }
    }

    async fn ci_class(&self, kind: &str, firmware: &str) -> String {
        let Ok(catalog) = self.model.lock().await.catalog() else {
            return String::new();
        };
        let mut classes = catalog
            .matching(kind, firmware)
            .into_iter()
            .map(|entry| entry.class_name.rsplit('.').next().unwrap_or_default());
        let Some(first) = classes.next() else {
            return String::new();
        };
        if classes.all(|class| class == first) {
            first.to_string()
        } else {
            String::new()
        }
    }

    fn ci_terminal(
        model: &Server,
        project: &str,
        net: &Network,
        unit: u8,
        channel: usize,
        app: u8,
    ) -> i32 {
        let Some(device) = net.units.get(&unit) else {
            return -1;
        };
        let params = model.stored_unit_pp_values(project, device);
        let parse = |s: &str| match s.strip_prefix("0x").or_else(|| s.strip_prefix('$')) {
            Some(hex) => u8::from_str_radix(hex, 16).ok(),
            None => s.parse::<u8>().ok(),
        };
        let application = params
            .get("Application")
            .and_then(|s| parse(s))
            .unwrap_or(app);
        let group = params
            .get(&format!("Ch{}GroupAddress", channel + 1))
            .map(String::as_str)
            .or_else(|| params.get("GroupAddress")?.split_whitespace().nth(channel))
            .and_then(parse)
            .filter(|g| *g != 255);
        group
            .and_then(|g| net.levels.get(&(application, g)))
            .copied()
            .map(i32::from)
            .unwrap_or(-1)
    }

    async fn ci(self: &Arc<Self>, client: &ClientState, tag: &str, words: &[&str]) -> Response {
        let [_, id, operation, selector, path, start, count, rest @ ..] = words else {
            return syntax(tag);
        };
        let (Ok(selector), Ok(start), Ok(count)) = (
            selector.parse::<u8>(),
            start.parse::<u16>(),
            count.parse::<u16>(),
        ) else {
            return syntax(tag);
        };
        let value = if operation.eq_ignore_ascii_case("set") {
            let [token] = rest else { return syntax(tag) };
            let Ok(v) = token.parse::<i32>() else {
                return syntax(tag);
            };
            Some(v)
        } else if operation.eq_ignore_ascii_case("get") && rest.is_empty() {
            None
        } else {
            return syntax(tag);
        };
        let answer = |s: String| err(tag, 310, &format!("310 {id} {s}"));
        let missing = || err(tag, 311, &format!("311 {id} 0"));
        if count == 0
            || count > 256
            || start.checked_add(count - 1).is_none()
            || (matches!(selector, 8 | 9) && count > 8)
        {
            return syntax(tag);
        }
        // Bl and Bg drain one error per query. Global Bl has no producer in build 2001.
        if selector == 1 {
            if start == 0 {
                return answer("0".into());
            }
            let id = start.to_string();
            if !self.bound_network(&id) {
                return answer("-1".into());
            }
            return answer(
                self.ci_errors
                    .lock()
                    .await
                    .pop_front()
                    .unwrap_or(0)
                    .to_string(),
            );
        }
        let (network, app) = if let Some(n) = self.addressed_network(path) {
            (n, 56)
        } else if let Some((path, application)) = path.rsplit_once('/') {
            let (Some(n), Some(app)) =
                (self.addressed_network(path), parse_application(application))
            else {
                return missing();
            };
            (n, app)
        } else {
            return missing();
        };
        let model = self.model.lock().await;
        let Some(net) = model
            .projects
            .get(&self.project)
            .and_then(|p| p.networks.get(&network))
        else {
            return missing();
        };
        let indices = (0..count).map(|i| start + i);
        let list = |values: Vec<i32>| {
            answer(
                values
                    .iter()
                    .map(i32::to_string)
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        };
        match selector {
            2 | 4 | 16 => {
                if selector == 16 && value.is_some_and(|v| v < 0) {
                    return syntax(tag);
                }
                if start + (count - 1) > 255 || !(48..=95).contains(&app) {
                    return syntax(tag);
                }
                let level = |g: u8| {
                    if let Some(level) = net.levels.get(&(app, g)) {
                        return i32::from(*level);
                    }
                    if model
                        .lighting_group_oid(&self.project, &format!("{network}/{app}/{g}"))
                        .is_some()
                    {
                        -2
                    } else {
                        -1
                    }
                };
                if selector == 16 {
                    let groups = indices
                        .map(|i| (i as u8, level(i as u8) != -1))
                        .collect::<Vec<_>>();
                    drop(model);
                    let mut ramps = self.ci_group_values.lock().await;
                    if let Some(v) = value {
                        if !groups[0].1 {
                            return answer("-1".into());
                        }
                        ramps.insert((network, app, start as u8), v);
                        return answer(v.to_string());
                    }
                    return list(
                        groups
                            .into_iter()
                            .map(|(g, exists)| {
                                if exists {
                                    *ramps.get(&(network, app, g)).unwrap_or(&0)
                                } else {
                                    -1
                                }
                            })
                            .collect(),
                    );
                }
                if let Some(v) = value {
                    if level(start as u8) == -1 {
                        return answer("-1".into());
                    }
                    drop(model);
                    let target = format!("//{}/{network}/{app}/{start}", self.project);
                    let command = if selector == 4 {
                        format!("{} {target}", if v > 0 { "ON" } else { "OFF" })
                    } else {
                        if !(0..=255).contains(&v) {
                            return syntax(tag);
                        }
                        let ramp = self
                            .ci_group_values
                            .lock()
                            .await
                            .get(&(network, app, start as u8))
                            .copied()
                            .unwrap_or(0);
                        format!("RAMP {target} {v} {ramp}")
                    };
                    let result = self.lighting(client, &command, tag).await;
                    return answer(
                        if result.status >= 400 {
                            -2
                        } else if selector == 4 {
                            1
                        } else {
                            v
                        }
                        .to_string(),
                    );
                }
                let values = indices.map(|i| level(i as u8)).collect::<Vec<_>>();
                if selector == 2 {
                    return list(values);
                }
                list(
                    values
                        .chunks(16)
                        .map(|block| {
                            block
                                .iter()
                                .enumerate()
                                .fold(0, |bits, (bit, &v)| bits | ((v > 0) as i32) << bit)
                        })
                        .collect(),
                )
            }
            8 | 9 => {
                if let Some(v) = value {
                    if selector != 9 || count != 1 || !(0..=255).contains(&v) {
                        return syntax(tag);
                    }
                    if client.access_level.unwrap_or_default() < CgateAccessLevel::Program {
                        return err(tag, 420, "420 Access denied.");
                    }
                    if !Self::recall_write_enabled(&model) {
                        return answer("-1".into());
                    }
                    drop(model);
                    let target = format!("//{}/{network}/p/{}", self.project, start / 256);
                    let result = self
                        .write_unit(tag, &target, Some((start as u8, &[v as u8])))
                        .await;
                    return answer(
                        match result.status {
                            200 => v,
                            401 | 420 => -1,
                            _ => -2,
                        }
                        .to_string(),
                    );
                }
                let floor = if selector == 8 {
                    CgateAccessLevel::Debug
                } else {
                    CgateAccessLevel::Program
                };
                if client.access_level.unwrap_or_default() < floor {
                    return err(tag, 420, "420 Access denied.");
                }
                drop(model);
                let mut values = Vec::new();
                while values.len() < count as usize {
                    let index = start + values.len() as u16;
                    let take = (count as usize - values.len()).min(256 - index as u8 as usize);
                    let target = format!("//{}/{network}/p/{}", self.project, index / 256);
                    let verb = if selector == 8 { "GETSTATUS" } else { "RECALL" };
                    match self
                        .read_bytes(tag, &target, verb, index as u8, take as u8)
                        .await
                    {
                        Ok(data) if data.len() == take => {
                            values.extend(data.into_iter().map(i32::from))
                        }
                        _ => values.extend(vec![-1; take]),
                    }
                }
                list(values)
            }
            5 => answer(net.physical.len().to_string()),
            6 => answer(
                net.levels
                    .keys()
                    .filter(|(a, _)| *a == app)
                    .count()
                    .to_string(),
            ),
            14 if value.is_none() => list(
                indices
                    .map(|i| match u8::try_from(i) {
                        Ok(unit) if net.physical.contains_key(&unit) => 0,
                        Ok(unit) if net.units.contains_key(&unit) => 2,
                        _ => -1,
                    })
                    .collect(),
            ),
            15 if value.is_none() => answer("0".into()),
            3 | 7 if value.is_none() => {
                let stride = if selector == 3 { 4 } else { 16 };
                list(
                    indices
                        .map(|i| {
                            let Ok(unit) = u8::try_from(i / stride) else {
                                return -1;
                            };
                            if selector == 3
                                && !net.physical.contains_key(&unit)
                                && net.units.contains_key(&unit)
                            {
                                return -2;
                            }
                            Self::ci_terminal(
                                &model,
                                &self.project,
                                net,
                                unit,
                                (i % stride) as usize,
                                app,
                            )
                        })
                        .collect(),
                )
            }
            10 if value.is_none() => {
                let samples = self.ci_samples.lock().await;
                list(
                    indices
                        .map(|i| {
                            let Ok(unit) = u8::try_from(i / 16) else {
                                return -1;
                            };
                            if !net.physical.contains_key(&unit) && !net.units.contains_key(&unit) {
                                return -1;
                            }
                            samples
                                .get(&(network, unit))
                                .filter(|data| data.first() == Some(&15))
                                .and_then(|data| data.get(1 + usize::from(i % 16)))
                                .copied()
                                .map(i32::from)
                                .unwrap_or(-1)
                        })
                        .collect(),
                )
            }
            11..=13 if value.is_none() => {
                let entries = indices
                    .map(|i| {
                        u8::try_from(i).ok().and_then(|unit| {
                            let u = net.physical.get(&unit).or_else(|| net.units.get(&unit))?;
                            Some((unit, u.unit_type.clone(), u.firmware.clone()))
                        })
                    })
                    .collect::<Vec<_>>();
                drop(model);
                let mut values = Vec::new();
                for entry in entries {
                    let Some((unit, kind, firmware)) = entry else {
                        values.push(-1);
                        continue;
                    };
                    let class = self.ci_class(&kind, &firmware).await;
                    let samples = self.ci_samples.lock().await;
                    let sample = samples.get(&(network, unit)).map(Vec::as_slice);
                    values.push(match (selector, class.as_str(), sample) {
                        (
                            11,
                            "CBusDinProOutputUnit"
                            | "CBusProRelayUnit"
                            | "CBusProDimmerUnit"
                            | "CBusDinProDimmerUnit",
                            _,
                        ) => -2,
                        (12, "CBusPECellUnit", Some([153, raw])) => {
                            ((f64::from(*raw) / 52.0).exp() * 25.0) as i32
                        }
                        (
                            13,
                            "CBusTemperatureSensor" | "CBusTemperatureSensorPro",
                            Some([14, hi, lo]),
                        ) => i32::from(u16::from_be_bytes([*hi, *lo])),
                        _ => -1,
                    });
                }
                list(values)
            }
            15 => {
                let Ok(unit) = u8::try_from(start) else {
                    return missing();
                };
                let Some(device) = net.physical.get(&unit).or_else(|| net.units.get(&unit)) else {
                    return missing();
                };
                if !matches!(net.state, NetworkState::Open | NetworkState::Ok) {
                    return missing();
                }
                let (kind, firmware) = (device.unit_type.clone(), device.firmware.clone());
                drop(model);
                let class = self.ci_class(&kind, &firmware).await;
                let target = format!("//{}/{network}/p/{unit}", self.project);
                let (generation, pci) = self.current_pci_epoch().await;
                // CI SET 15 refreshes the device's class-specific sample.
                // DIN Pro current-sense channels use IDENTIFY 15, not GETSTATUS.
                let (field, bytes) = match class.as_str() {
                    "CBusProRelayUnit" | "CBusProDimmerUnit" => {
                        let Ok(route) = self.route_to_network(network).await else {
                            return missing();
                        };
                        let reply = if route.is_empty() {
                            pci.identify_first(unit, 15).await
                        } else {
                            pci.identify_first_routed_once(&route, unit, 15).await
                        };
                        (15, reply.ok().flatten())
                    }
                    _ => {
                        let (offset, len) = match class.as_str() {
                            "CBusPECellUnit" => (153, 1),
                            "CBusTemperatureSensor" | "CBusTemperatureSensorPro" => (14, 2),
                            _ => (0, 1),
                        };
                        (
                            offset,
                            self.read_bytes(tag, &target, "GETSTATUS", offset, len)
                                .await
                                .ok(),
                        )
                    }
                };
                let Some(_guard) = self.pci_commit_guard(generation, &pci).await else {
                    return answer("-2".into());
                };
                let mut samples = self.ci_samples.lock().await;
                samples.remove(&(network, unit));
                if let Some(mut bytes) = bytes {
                    bytes.insert(0, field);
                    samples.insert((network, unit), bytes);
                }
                answer("0".into())
            }
            _ => syntax(tag),
        }
    }
}
