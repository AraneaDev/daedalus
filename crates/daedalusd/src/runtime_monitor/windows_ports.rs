use crate::process::inventory::ProcessTree;
use crate::runtime_monitor::{LocalPortObservation, LocalProbeFailure};
use daedalus_proto::{PortMapping, PortSource};
use std::collections::{BTreeSet, HashMap};
use std::mem::{offset_of, size_of};
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA, ERROR_SUCCESS,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
    MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

pub fn discover_local_ports_for_roots(roots: &[u32]) -> Vec<PortMapping> {
    try_discover_local_ports_for_roots(roots).unwrap_or_default()
}

pub(in crate::runtime_monitor) fn try_discover_local_ports_for_roots(
    roots: &[u32],
) -> LocalPortObservation {
    if roots.iter().all(|&pid| pid == 0) {
        return Ok(Vec::new());
    }
    Ok(WindowsPortInventory::capture()?.ports_for_roots(roots))
}

pub(in crate::runtime_monitor) fn discover_local_ports_for_batch(
    root_sets: &[Vec<u32>],
) -> Vec<LocalPortObservation> {
    if root_sets.iter().all(Vec::is_empty) {
        return vec![Ok(Vec::new()); root_sets.len()];
    }
    let inventory = WindowsPortInventory::capture();
    root_sets
        .iter()
        .map(|roots| {
            if roots.is_empty() {
                Ok(Vec::new())
            } else {
                inventory
                    .as_ref()
                    .map(|inventory| inventory.ports_for_roots(roots))
                    .map_err(|&error| error)
            }
        })
        .collect()
}

struct WindowsPortInventory {
    processes: ProcessTree,
    ports_by_pid: HashMap<u32, Vec<u16>>,
}

impl WindowsPortInventory {
    fn capture() -> Result<Self, LocalProbeFailure> {
        let processes =
            ProcessTree::capture().map_err(LocalProbeFailure::WindowsProcessInventory)?;
        let mut ports_by_pid = HashMap::new();
        for family in [AF_INET, AF_INET6] {
            let table = listener_table(family)
                .map_err(|code| LocalProbeFailure::WindowsListenerTable { family, code })?;
            let rows =
                listener_rows(&table, family).ok_or(LocalProbeFailure::WindowsListenerTable {
                    family,
                    code: ERROR_INVALID_DATA,
                })?;
            for (pid, port) in rows {
                ports_by_pid.entry(pid).or_insert_with(Vec::new).push(port);
            }
        }
        Ok(Self {
            processes,
            ports_by_pid,
        })
    }

    fn ports_for_roots(&self, roots: &[u32]) -> Vec<PortMapping> {
        let ports: BTreeSet<_> = self
            .processes
            .descendants_including_roots(roots)
            .into_iter()
            .filter_map(|pid| self.ports_by_pid.get(&pid))
            .flatten()
            .copied()
            .collect();
        ports
            .into_iter()
            .map(|host_port| PortMapping {
                host_port,
                container_port: None,
                service: None,
                source: PortSource::LocalProcess,
            })
            .collect()
    }
}

fn listener_rows(table: &[u32], family: u16) -> Option<impl Iterator<Item = (u32, u16)>> {
    let count = *table.first()? as usize;
    // SDK offsets include any padding between the count and the first row.
    // The port and owner fields in both families are DWORDs.
    let (start, row_size, owner, local_port) = if family == AF_INET {
        (
            offset_of!(MIB_TCPTABLE_OWNER_PID, table),
            size_of::<MIB_TCPROW_OWNER_PID>(),
            offset_of!(MIB_TCPROW_OWNER_PID, dwOwningPid),
            offset_of!(MIB_TCPROW_OWNER_PID, dwLocalPort),
        )
    } else {
        (
            offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
            size_of::<MIB_TCP6ROW_OWNER_PID>(),
            offset_of!(MIB_TCP6ROW_OWNER_PID, dwOwningPid),
            offset_of!(MIB_TCP6ROW_OWNER_PID, dwLocalPort),
        )
    };
    let word = size_of::<u32>();
    let rows = table.get(start / word..)?.chunks_exact(row_size / word);
    if rows.len() < count {
        return None;
    }
    Some(rows.take(count).filter_map(move |row| {
        let pid = row[owner / word];
        let port = u16::from_be(row[local_port / word] as u16);
        (pid != 0 && port != 0).then_some((pid, port))
    }))
}

fn listener_table(family: u16) -> Result<Vec<u32>, u32> {
    // Both IP Helper table layouts are DWORD-aligned. A table can grow between calls.
    let mut data = vec![0u32; 256];
    for _ in 0..5 {
        let mut bytes = u32::try_from(std::mem::size_of_val(data.as_slice()))
            .map_err(|_| ERROR_INSUFFICIENT_BUFFER)?;
        // SAFETY: data has space for bytes writable bytes and IP Helper does not retain it.
        let status = unsafe {
            GetExtendedTcpTable(
                data.as_mut_ptr().cast(),
                &mut bytes,
                0,
                u32::from(family),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match status {
            ERROR_SUCCESS if bytes as usize <= std::mem::size_of_val(data.as_slice()) => {
                data.truncate(bytes as usize / size_of::<u32>());
                return Ok(data);
            }
            ERROR_SUCCESS => return Err(ERROR_INVALID_DATA),
            ERROR_INSUFFICIENT_BUFFER => {
                data.resize((bytes as usize).div_ceil(size_of::<u32>()), 0);
            }
            code => return Err(code),
        }
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_batch_attributes_a_live_listener_only_to_its_owning_tree() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let own_pid = std::process::id();
        // UINT32_MAX is outside the Windows process ID allocation range.
        let samples = discover_local_ports_for_batch(&[vec![own_pid], vec![u32::MAX], Vec::new()]);
        let own_ports = samples[0].as_ref().unwrap();
        assert!(own_ports.iter().any(|entry| entry.host_port == port));
        assert!(samples[1].as_ref().unwrap().is_empty());
        assert!(samples[2].as_ref().unwrap().is_empty());
    }

    #[test]
    fn windows_listener_rows_distinguish_empty_tables_from_incomplete_tables() {
        for family in [AF_INET, AF_INET6] {
            assert_eq!(listener_rows(&[0], family).unwrap().next(), None);
            assert!(listener_rows(&[1], family).is_none());
            assert!(listener_rows(&[], family).is_none());
        }
    }
}
