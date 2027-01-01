//! A device filter for a cgroup: the mechanism behind systemd's DeviceAllow=
//! and container device rules, used here to deny one GPU instead.
//!
//! The kernel runs the filter whenever a process in the cgroup opens a device
//! node. It stays attached without any process of ours, until it is detached or
//! the computer restarts. Files that are already open are not affected.

use crate::holders::NodeSet;
use std::ffi::c_long;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const NAME: &[u8] = b"hidedgpu";

// From <linux/bpf.h>.
const PROG_LOAD: c_long = 5;
const PROG_ATTACH: c_long = 8;
const PROG_DETACH: c_long = 9;
const PROG_GET_FD_BY_ID: c_long = 13;
const OBJ_GET_INFO_BY_FD: c_long = 15;
const PROG_QUERY: c_long = 16;
const TYPE_CGROUP_DEVICE: u32 = 15;
const CGROUP_DEVICE: u32 = 6;
const ALLOW_MULTI: u32 = 2;
const GET_CURRENT_CGROUP_ID: i32 = 80;
const CHAR_DEVICE: i32 = 2;

/// One instruction, laid out like `struct bpf_insn`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Insn {
    code: u8,
    /// Destination register in the low half, source register in the high half.
    regs: u8,
    off: i16,
    imm: i32,
}

const LOAD_WORD: u8 = 0x61; // dst = *(u32 *)(src + off)
const LOAD_IMM64: u8 = 0x18; // dst = 64-bit constant; takes two slots
const AND: u8 = 0x57; // dst &= imm
const MOV: u8 = 0xb7; // dst = imm
const JUMP: u8 = 0x05;
const JUMP_NE: u8 = 0x55; // if dst != imm
const JUMP_EQ_REG: u8 = 0x1d; // if dst == src
const CALL: u8 = 0x85;
const EXIT: u8 = 0x95;

fn insn(code: u8, dst: u8, src: u8, off: i16, imm: i32) -> Insn {
    Insn { code, regs: src << 4 | dst, off, imm }
}

/// Deny `nodes` to everyone except the cgroups in `exempt`.
pub fn program(nodes: &NodeSet, exempt: &[u64]) -> Vec<Insn> {
    let mut p = Vec::new();
    let (mut to_allow, mut to_deny) = (Vec::new(), Vec::new());
    // The context holds three words: access and type, major, minor.
    p.push(insn(LOAD_WORD, 2, 1, 0, 0));
    p.push(insn(AND, 2, 0, 0, 0xffff));
    to_allow.push(p.len());
    p.push(insn(JUMP_NE, 2, 0, 0, CHAR_DEVICE));
    p.push(insn(LOAD_WORD, 6, 1, 4, 0));
    p.push(insn(LOAD_WORD, 7, 1, 8, 0));
    for n in &nodes.0 {
        p.push(insn(JUMP_NE, 6, 0, if n.minor.is_some() { 2 } else { 1 }, n.major as i32));
        if let Some(minor) = n.minor {
            p.push(insn(JUMP_NE, 7, 0, 1, minor as i32));
        }
        to_deny.push(p.len());
        p.push(insn(JUMP, 0, 0, 0, 0));
    }
    to_allow.push(p.len());
    p.push(insn(JUMP, 0, 0, 0, 0));

    let deny = p.len();
    if !exempt.is_empty() {
        p.push(insn(CALL, 0, 0, 0, GET_CURRENT_CGROUP_ID));
    }
    for id in exempt {
        p.push(insn(LOAD_IMM64, 1, 0, 0, *id as u32 as i32));
        p.push(insn(0, 0, 0, 0, (*id >> 32) as u32 as i32));
        to_allow.push(p.len());
        p.push(insn(JUMP_EQ_REG, 0, 1, 0, 0));
    }
    p.push(insn(MOV, 0, 0, 0, 0));
    p.push(insn(EXIT, 0, 0, 0, 0));

    let allow = p.len();
    p.push(insn(MOV, 0, 0, 0, 1));
    p.push(insn(EXIT, 0, 0, 0, 0));
    for (jumps, target) in [(to_allow, allow), (to_deny, deny)] {
        for at in jumps {
            p[at].off = (target - at - 1) as i16;
        }
    }
    p
}

fn bpf<T>(command: c_long, attr: &mut T) -> io::Result<i32> {
    // SAFETY: every `attr` below is a zero-padded prefix of `union bpf_attr`
    // whose pointers refer to buffers that outlive the call.
    let r = unsafe { libc::syscall(libc::SYS_bpf, command, attr as *mut T, size_of::<T>()) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r as i32) }
}

/// Have the kernel verify the filter, without putting it to use.
pub fn load(program: &[Insn]) -> io::Result<OwnedFd> {
    #[repr(C)]
    struct Attr {
        prog_type: u32,
        insn_cnt: u32,
        insns: u64,
        license: u64,
        log_level: u32,
        log_size: u32,
        log_buf: u64,
        kern_version: u32,
        prog_flags: u32,
        name: [u8; 16],
        ifindex: u32,
        expected_attach_type: u32,
    }
    let mut name = [0; 16];
    name[..NAME.len()].copy_from_slice(NAME);
    let mut attr = Attr {
        prog_type: TYPE_CGROUP_DEVICE,
        insn_cnt: program.len() as u32,
        insns: program.as_ptr() as u64,
        license: c"MIT".as_ptr() as u64,
        log_level: 0,
        log_size: 0,
        log_buf: 0,
        kern_version: 0,
        prog_flags: 0,
        name,
        ifindex: 0,
        expected_attach_type: CGROUP_DEVICE,
    };
    let fd = bpf(PROG_LOAD, &mut attr)?;
    // SAFETY: the kernel just returned this descriptor to us.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[repr(C)]
struct AttachAttr {
    target_fd: u32,
    program_fd: u32,
    attach_type: u32,
    flags: u32,
}

/// Attach next to whatever systemd or others attached: all must agree.
pub fn attach(cgroup: &impl AsRawFd, program: &OwnedFd) -> io::Result<()> {
    let mut attr = AttachAttr {
        target_fd: cgroup.as_raw_fd() as u32,
        program_fd: program.as_raw_fd() as u32,
        attach_type: CGROUP_DEVICE,
        flags: ALLOW_MULTI,
    };
    bpf(PROG_ATTACH, &mut attr).map(drop)
}

/// Our own filters on a cgroup, recognised by name. Normally none or one.
pub fn attached(cgroup: &impl AsRawFd) -> io::Result<Vec<OwnedFd>> {
    #[repr(C)]
    struct Query {
        target_fd: u32,
        attach_type: u32,
        query_flags: u32,
        attach_flags: u32,
        ids: u64,
        count: u32,
        padding: u32,
    }
    let mut ids = [0u32; 64]; // the kernel's own limit per cgroup
    let mut query = Query {
        target_fd: cgroup.as_raw_fd() as u32,
        attach_type: CGROUP_DEVICE,
        query_flags: 0,
        attach_flags: 0,
        ids: ids.as_mut_ptr() as u64,
        count: ids.len() as u32,
        padding: 0,
    };
    bpf(PROG_QUERY, &mut query)?;
    let mut ours = Vec::new();
    for id in &ids[..query.count as usize] {
        let mut by_id = [*id, 0, 0];
        let fd = match bpf(PROG_GET_FD_BY_ID, &mut by_id) {
            // SAFETY: the kernel just returned this descriptor to us.
            Ok(fd) => unsafe { OwnedFd::from_raw_fd(fd) },
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        // `struct bpf_prog_info` has the name at offset 64.
        #[repr(C)]
        struct Info {
            before: [u64; 8],
            name: [u8; 16],
        }
        #[repr(C)]
        struct InfoAttr {
            fd: u32,
            len: u32,
            info: u64,
        }
        let mut info = Info { before: [0; 8], name: [0; 16] };
        let mut attr = InfoAttr {
            fd: fd.as_raw_fd() as u32,
            len: size_of::<Info>() as u32,
            info: &mut info as *mut Info as u64,
        };
        bpf(OBJ_GET_INFO_BY_FD, &mut attr)?;
        if info.name.starts_with(NAME) && info.name[NAME.len()] == 0 {
            ours.push(fd);
        }
    }
    Ok(ours)
}

pub fn detach(cgroup: &impl AsRawFd) -> io::Result<()> {
    for program in attached(cgroup)? {
        let mut attr = AttachAttr {
            target_fd: cgroup.as_raw_fd() as u32,
            program_fd: program.as_raw_fd() as u32,
            attach_type: CGROUP_DEVICE,
            flags: 0,
        };
        bpf(PROG_DETACH, &mut attr)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holders::{Kind, Node};

    /// Executes a filter the way the kernel would. Returns whether it allows.
    fn run(p: &[Insn], kind: u32, major: u32, minor: u32, cgroup: u64) -> bool {
        let context = [2 << 16 | kind, major, minor];
        let (mut r, mut pc, mut defined) = ([0u64; 11], 0usize, [false; 11]);
        defined[1] = true;
        loop {
            let i = p[pc];
            let (dst, src) = ((i.regs & 15) as usize, (i.regs >> 4) as usize);
            pc += 1;
            let mut jump = |yes: bool| {
                assert!(i.off >= 0, "old kernels reject backward jumps");
                if yes {
                    pc += i.off as usize;
                }
            };
            match i.code {
                LOAD_WORD => {
                    assert!(src == 1 && defined[1], "r1 must still be the context");
                    r[dst] = context[i.off as usize / 4] as u64;
                    defined[dst] = true;
                }
                LOAD_IMM64 => {
                    r[dst] = i.imm as u32 as u64 | (p[pc].imm as u32 as u64) << 32;
                    defined[dst] = true;
                    pc += 1;
                }
                AND => r[dst] &= i.imm as u64,
                MOV => {
                    r[dst] = i.imm as u64;
                    defined[dst] = true;
                }
                JUMP => jump(true),
                JUMP_NE => {
                    assert!(defined[dst]);
                    jump(r[dst] != i.imm as u64)
                }
                JUMP_EQ_REG => {
                    assert!(defined[dst] && defined[src]);
                    jump(r[dst] == r[src])
                }
                CALL => {
                    assert_eq!(i.imm, GET_CURRENT_CGROUP_ID);
                    defined[1..6].fill(false);
                    r[0] = cgroup;
                    defined[0] = true;
                }
                EXIT => {
                    assert!(defined[0]);
                    return r[0] == 1;
                }
                other => panic!("unknown instruction {other:#x}"),
            }
        }
    }

    fn nodes() -> NodeSet {
        let node = |major, minor| Node { major, minor, label: String::new(), kind: Kind::Pinned };
        NodeSet(vec![node(195, None), node(226, Some(0)), node(226, Some(129)), node(89, Some(5))])
    }

    #[test]
    fn filter_denies_the_gpu_and_nothing_else() {
        let kwin = 0x1_0000_2a5c; // needs more than 32 bits
        let p = program(&nodes(), &[77, kwin]);
        let app = 0x2a5c; // the same low 32 bits as KWin
        for (major, minor) in [(195, 0), (195, 254), (195, 255), (226, 0), (226, 129), (89, 5)] {
            assert!(!run(&p, 2, major, minor, app), "{major}:{minor} must be denied");
            assert!(run(&p, 2, major, minor, kwin), "{major}:{minor} must work for KWin");
            assert!(run(&p, 2, major, minor, 77));
        }
        // The Intel GPU, /dev/null, a disk that shares a major number.
        for (kind, major, minor) in [(2, 226, 1), (2, 226, 128), (2, 89, 4), (2, 1, 3), (1, 195, 0)] {
            assert!(run(&p, kind, major, minor, app), "{major}:{minor} must stay available");
        }
    }

    #[test]
    fn filter_works_without_exemptions() {
        let p = program(&nodes(), &[]);
        assert!(!run(&p, 2, 195, 0, 1));
        assert!(run(&p, 2, 226, 1, 1));
    }
}
