use std::path::Path;

pub fn find_unix_socket_inode<'a>(unix_table: &'a str, target_path: &str) -> Option<&'a str> {
    for line in unix_table.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 8 && parts[7] == target_path {
            return Some(parts[6]);
        }
    }
    None
}

pub fn parse_ppid_from_status(status: &str) -> Option<u32> {
    for sline in status.lines() {
        if let Some(rest) = sline.strip_prefix("PPid:")
            && let Ok(ppid) = rest.trim().parse::<u32>()
            && ppid > 1
        {
            return Some(ppid);
        }
    }
    None
}

pub fn resolve_socket_client_pid(sock_path: &Path) -> Option<u32> {
    let target = sock_path.to_str()?;
    let unix_table = std::fs::read_to_string("/proc/net/unix").ok()?;
    let inode = find_unix_socket_inode(&unix_table, target)?;
    let want_link = format!("socket:[{inode}]");
    let proc_dir = std::fs::read_dir("/proc").ok()?;
    for entry in proc_dir.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(link) = std::fs::read_link(fd.path())
                && link.to_str() == Some(want_link.as_str())
            {
                if let Ok(status) = std::fs::read_to_string(entry.path().join("status"))
                    && let Some(ppid) = parse_ppid_from_status(&status)
                {
                    return Some(ppid);
                }
                return pid_str.parse::<u32>().ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_unix_and_status_ppid() {
        let table = "Num RefCount Protocol Flags Type St Inode Path\n\
                     00000000: 00000002 00000000 00010000 0001 01 98765 /run/user/1000/pitui/daemon-abc.sock\n";
        assert_eq!(
            find_unix_socket_inode(table, "/run/user/1000/pitui/daemon-abc.sock"),
            Some("98765")
        );
        assert_eq!(find_unix_socket_inode(table, "/missing"), None);

        assert_eq!(
            parse_ppid_from_status("Name:\tpi\nPPid:\t4123\n"),
            Some(4123)
        );
        assert_eq!(parse_ppid_from_status("Name:\tinit\nPPid:\t1\n"), None);
    }
}
