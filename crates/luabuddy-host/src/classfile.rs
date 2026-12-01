use crate::callables;

enum Bridge {
    Callable,
    Event,
    Workshop,
}

/// A method the bridge declares native, and the private name that keeps its
/// original body when the bridge calls through to it.
pub(crate) struct Target {
    pub(crate) name: &'static str,
    pub(crate) descriptor: &'static str,
    pub(crate) original: Option<&'static str>,
}

impl Bridge {
    fn targets(&self) -> &'static [Target] {
        match self {
            Bridge::Callable => &[Target {
                name: callables::METHOD_NAME,
                descriptor: callables::DESCRIPTOR,
                original: None,
            }],
            Bridge::Event => &[Target {
                name: "trigger",
                descriptor: crate::events::DESCRIPTOR,
                original: Some(crate::events::ORIGINAL),
            }],
            Bridge::Workshop => &crate::download_events::TARGETS,
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8], String> {
        let end = self
            .position
            .checked_add(size)
            .ok_or("classfile offset overflow")?;
        let result = self
            .bytes
            .get(self.position..end)
            .ok_or("truncated classfile")?;
        self.position = end;
        Ok(result)
    }

    fn u1(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u2(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }
    fn u4(&mut self) -> Result<u32, String> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn skip_attributes(&mut self) -> Result<(), String> {
        let count = self.u2()?;
        for _ in 0..count {
            self.u2()?;
            let length = self.u4()? as usize;
            self.take(length)?;
        }
        Ok(())
    }
}

/// Replaces only the existing, verified no-op callable body with a native declaration.
/// No instructions, helper classes, or application bytecode are inserted.
pub(crate) fn native_callable(bytes: &[u8]) -> Result<Vec<u8>, String> {
    native_method(bytes, Bridge::Callable)
}

/// Retains the fingerprint-checked dispatcher as a private method and exposes
/// its original signature through JNI. The original Code attribute is unchanged.
pub(crate) fn native_event(bytes: &[u8]) -> Result<Vec<u8>, String> {
    native_method(bytes, Bridge::Event)
}

/// Retains both fingerprint-checked Workshop download callbacks as private
/// methods and exposes their original signatures through JNI.
pub(crate) fn native_workshop(bytes: &[u8]) -> Result<Vec<u8>, String> {
    native_method(bytes, Bridge::Workshop)
}

fn native_method(bytes: &[u8], bridge: Bridge) -> Result<Vec<u8>, String> {
    let mut reader = Reader { bytes, position: 0 };
    if reader.u4()? != 0xcafe_babe {
        return Err("invalid classfile magic".to_owned());
    }
    reader.take(4)?;
    let pool_count = reader.u2()? as usize;
    let mut utf8 = vec![None; pool_count];
    let mut index = 1;
    while index < pool_count {
        match reader.u1()? {
            1 => {
                let length = reader.u2()? as usize;
                utf8[index] = Some(reader.take(length)?);
            }
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => {
                reader.take(4)?;
            }
            5 | 6 => {
                reader.take(8)?;
                index += 1;
            }
            7 | 8 | 16 | 19 | 20 => {
                reader.take(2)?;
            }
            15 => {
                reader.take(3)?;
            }
            tag => return Err(format!("unsupported classfile constant tag {tag}")),
        }
        index += 1;
    }
    let pool_end = reader.position;
    let targets = bridge.targets();
    // Each retained original gets one new name constant, appended in order.
    let originals: Vec<&str> = targets
        .iter()
        .filter_map(|target| target.original)
        .collect();
    if originals
        .iter()
        .any(|name| utf8.contains(&Some(name.as_bytes())))
    {
        return Err("bridge method name already exists".into());
    }
    reader.take(6)?;
    let interfaces = reader.u2()? as usize;
    reader.take(interfaces * 2)?;
    let fields = reader.u2()?;
    for _ in 0..fields {
        reader.take(6)?;
        reader.skip_attributes()?;
    }
    let methods_offset = reader.position;
    let methods = reader.u2()?;
    let new_pool_count =
        u16::try_from(pool_count + originals.len()).map_err(|_| "bridge constant pool is full")?;
    let new_methods = u16::try_from(methods as usize + originals.len())
        .map_err(|_| "bridge method table is full")?;
    let mut output = Vec::with_capacity(bytes.len() + 64);
    output.extend_from_slice(&bytes[..8]);
    output.extend_from_slice(&new_pool_count.to_be_bytes());
    output.extend_from_slice(&bytes[10..pool_end]);
    for name in &originals {
        output.push(1);
        output.extend_from_slice(&(name.len() as u16).to_be_bytes());
        output.extend_from_slice(name.as_bytes());
    }
    output.extend_from_slice(&bytes[pool_end..methods_offset]);
    output.extend_from_slice(&new_methods.to_be_bytes());
    let mut copied = reader.position;
    let mut changed = vec![false; targets.len()];
    for _ in 0..methods {
        let method_start = reader.position;
        let flags = reader.u2()?;
        let name = reader.u2()? as usize;
        let descriptor = reader.u2()? as usize;
        let attributes = reader.u2()?;
        let method_name = utf8.get(name).copied().flatten();
        let method_descriptor = utf8.get(descriptor).copied().flatten();
        let target = targets.iter().position(|target| {
            method_name == Some(target.name.as_bytes())
                && method_descriptor == Some(target.descriptor.as_bytes())
        });
        let mut retained = Vec::new();
        let mut code = None;
        for _ in 0..attributes {
            let start = reader.position;
            let attribute_name = reader.u2()? as usize;
            let length = reader.u4()? as usize;
            let body = reader.take(length)?;
            if target.is_some()
                && utf8.get(attribute_name).copied().flatten() == Some(b"Code".as_slice())
            {
                if code.is_some() {
                    return Err("duplicate method Code attribute".into());
                }
                code = Some(body);
            } else if target.is_some() {
                retained.push(&bytes[start..reader.position]);
            }
        }
        let Some(target) = target else {
            continue;
        };
        if changed[target] || flags != 0x0001 {
            return Err("unsupported duplicate/native/abstract/static bridge target".to_owned());
        }
        let body = code.ok_or("bridge target has no Code attribute")?;
        let mut code_reader = Reader {
            bytes: body,
            position: 0,
        };
        let max_stack = code_reader.u2()?;
        let max_locals = code_reader.u2()?;
        let code_size = code_reader.u4()? as usize;
        let instructions = code_reader.take(code_size)?;
        match bridge {
            Bridge::Callable => {
                if max_stack != 1 || max_locals != 3 || instructions != callables::ORIGINAL_CODE {
                    return Err("callable method is no longer the expected host no-op".into());
                }
            }
            Bridge::Event => crate::events::verify(instructions)?,
            Bridge::Workshop => crate::download_events::verify(&targets[target], instructions)?,
        }
        let exceptions = code_reader.u2()? as usize;
        if matches!(bridge, Bridge::Callable) && exceptions != 0 {
            return Err("unexpected callable exception table".into());
        }
        code_reader.take(exceptions * 8)?;
        code_reader.skip_attributes()?;
        if code_reader.position != body.len() {
            return Err("malformed bridge Code attribute".to_owned());
        }
        output.extend_from_slice(&bytes[copied..method_start]);
        output.extend_from_slice(&(flags | 0x0100).to_be_bytes());
        output.extend_from_slice(&(name as u16).to_be_bytes());
        output.extend_from_slice(&(descriptor as u16).to_be_bytes());
        output.extend_from_slice(&(retained.len() as u16).to_be_bytes());
        for attribute in retained {
            output.extend_from_slice(attribute);
        }
        if let Some(original) = targets[target].original {
            let constant = pool_count
                + originals
                    .iter()
                    .position(|name| *name == original)
                    .ok_or("bridge original name missing")?;
            // A private method is never dispatched virtually, so neither the
            // final Event class nor a subclass can route it back to the bridge.
            output.extend_from_slice(&0x1002_u16.to_be_bytes());
            output.extend_from_slice(&(constant as u16).to_be_bytes());
            output.extend_from_slice(&bytes[method_start + 4..reader.position]);
        }
        copied = reader.position;
        changed[target] = true;
    }
    reader.skip_attributes()?;
    if reader.position != bytes.len() {
        return Err("trailing classfile data".to_owned());
    }
    if changed.contains(&false) {
        return Err("host bridge target method not found".to_owned());
    }
    output.extend_from_slice(&bytes[copied..]);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::native_callable;

    #[test]
    fn missing_header_and_truncated_constant_pool_are_rejected() {
        for length in 0..10 {
            assert!(native_callable(&vec![0; length]).is_err());
        }
        let truncated_utf8 = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 69, 0, 2, 1, 0xff, 0xff];
        assert!(native_callable(&truncated_utf8).is_err());
    }

    #[test]
    fn unknown_constant_pool_tags_are_rejected() {
        let unsupported_constant = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 69, 0, 2, 0xff];
        assert!(native_callable(&unsupported_constant).is_err());
    }
}
