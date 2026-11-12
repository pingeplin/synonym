use crate::FileId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    File,
    Folder,
}

/// The `capabilities` object of `Files get` v3 / `list` v2 (docs/research/live-probe-2026-11-09.md §7.1).
/// A flag the NAS does not send is `false`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Capabilities {
    pub can_auto_lock: bool,
    pub can_comment: bool,
    pub can_delete: bool,
    pub can_download: bool,
    pub can_encrypt: bool,
    pub can_lock: bool,
    pub can_organize: bool,
    pub can_preview: bool,
    pub can_read: bool,
    pub can_rename: bool,
    pub can_share: bool,
    pub can_sync: bool,
    pub can_write: bool,
}

impl Capabilities {
    /// Stable encoding: one bit per flag, in field declaration order, most significant bit first.
    pub fn to_bytes(&self) -> [u8; 2] {
        let flags = [
            self.can_auto_lock,
            self.can_comment,
            self.can_delete,
            self.can_download,
            self.can_encrypt,
            self.can_lock,
            self.can_organize,
            self.can_preview,
            self.can_read,
            self.can_rename,
            self.can_share,
            self.can_sync,
            self.can_write,
        ];
        let bits = flags.iter().enumerate().fold(0u16, |acc, (i, &on)| acc | (u16::from(on) << (15 - i)));
        bits.to_be_bytes()
    }

    /// Inverse of `Capabilities::to_bytes` (one bit per flag, declaration order, most significant bit first).
    pub fn from_bytes(bytes: [u8; 2]) -> Capabilities {
        let bits = u16::from_be_bytes(bytes);
        let flag = |i: u32| bits & (1 << (15 - i)) != 0;
        Capabilities {
            can_auto_lock: flag(0),
            can_comment: flag(1),
            can_delete: flag(2),
            can_download: flag(3),
            can_encrypt: flag(4),
            can_lock: flag(5),
            can_organize: flag(6),
            can_preview: flag(7),
            can_read: flag(8),
            can_rename: flag(9),
            can_share: flag(10),
            can_sync: flag(11),
            can_write: flag(12),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub file_id: FileId,
    pub parent_id: FileId,
    pub name: String,
    pub kind: ItemKind,
    pub size: u64,
    pub hash: String,
    pub change_id: u64,
    pub modified_time: i64,
    pub capabilities: Capabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewKind {
    MyDrive,
    TeamFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub name: String,
    pub root: FileId,
    pub kind: ViewKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_capability_flag_changes_the_encoding() {
        let none = Capabilities::default().to_bytes();
        let single: Vec<[u8; 2]> = (0..13)
            .map(|i| {
                let mut c = Capabilities::default();
                let flags = [
                    &mut c.can_auto_lock,
                    &mut c.can_comment,
                    &mut c.can_delete,
                    &mut c.can_download,
                    &mut c.can_encrypt,
                    &mut c.can_lock,
                    &mut c.can_organize,
                    &mut c.can_preview,
                    &mut c.can_read,
                    &mut c.can_rename,
                    &mut c.can_share,
                    &mut c.can_sync,
                    &mut c.can_write,
                ];
                *flags.into_iter().nth(i).unwrap() = true;
                c.to_bytes()
            })
            .collect();

        for (i, bytes) in single.iter().enumerate() {
            assert_ne!(*bytes, none, "flag {i} is not encoded");
            for other in &single[i + 1..] {
                assert_ne!(bytes, other, "flag {i} collides with another flag");
            }
        }
    }

    #[test]
    fn encoding_is_fixed_across_versions() {
        let c = Capabilities { can_auto_lock: true, can_write: true, ..Capabilities::default() };
        assert_eq!(c.to_bytes(), [0b1000_0000, 0b0000_1000]);
    }

    fn single_flags() -> Vec<Capabilities> {
        (0..13)
            .map(|i| {
                let mut c = Capabilities::default();
                let flags = [
                    &mut c.can_auto_lock,
                    &mut c.can_comment,
                    &mut c.can_delete,
                    &mut c.can_download,
                    &mut c.can_encrypt,
                    &mut c.can_lock,
                    &mut c.can_organize,
                    &mut c.can_preview,
                    &mut c.can_read,
                    &mut c.can_rename,
                    &mut c.can_share,
                    &mut c.can_sync,
                    &mut c.can_write,
                ];
                *flags.into_iter().nth(i).unwrap() = true;
                c
            })
            .collect()
    }

    #[test]
    fn capabilities_round_trip_through_drive_model_encoding() {
        let all = Capabilities {
            can_auto_lock: true,
            can_comment: true,
            can_delete: true,
            can_download: true,
            can_encrypt: true,
            can_lock: true,
            can_organize: true,
            can_preview: true,
            can_read: true,
            can_rename: true,
            can_share: true,
            can_sync: true,
            can_write: true,
        };
        let mut cases = single_flags();
        cases.push(Capabilities::default());
        cases.push(all);
        for c in cases {
            assert_eq!(Capabilities::from_bytes(c.to_bytes()), c);
        }
    }
}
