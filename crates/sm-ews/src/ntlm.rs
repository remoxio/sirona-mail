// NTLMv2 sign-in (MS-NLMP), for Exchange servers that turned Basic off.

use hmac::{Hmac, KeyInit, Mac};
use md4::{Digest, Md4};
use md5::Md5;
use sha2::{Sha256, Sha384, Sha512};

const SIGNATURE: &[u8] = b"NTLMSSP\0";
// Unicode, OEM, target, NTLM, always sign, extended session security, target info, 128 and 56 bit.
const FLAGS: u32 = 0xA088_8207;

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn hmac_md5(key: &[u8], parts: &[&[u8]]) -> [u8; 16] {
    let mut mac = <Hmac<Md5> as KeyInit>::new_from_slice(key).expect("HMAC takes any key");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

// `DOMAIN\user` names the domain; `user@domain` and a bare name leave it to the server.
fn split(username: &str) -> (&str, &str) {
    username.split_once('\\').unwrap_or(("", username))
}

pub fn negotiate() -> Vec<u8> {
    [SIGNATURE, &1u32.to_le_bytes(), &FLAGS.to_le_bytes(), &[0; 16]].concat()
}

// The server's challenge and its target info.
pub fn challenge(message: &[u8]) -> Option<([u8; 8], Vec<u8>)> {
    if message.get(..8)? != SIGNATURE || message.get(8..12)? != 2u32.to_le_bytes() {
        return None;
    }
    let challenge = message.get(24..32)?.try_into().ok()?;
    let length = u16::from_le_bytes(message.get(40..42)?.try_into().ok()?) as usize;
    let offset = u32::from_le_bytes(message.get(44..48)?.try_into().ok()?) as usize;
    Some((challenge, message.get(offset..offset + length)?.to_vec()))
}

fn ntowf(username: &str, password: &str) -> [u8; 16] {
    let (domain, user) = split(username);
    let hash = Md4::digest(utf16(password));
    hmac_md5(&hash, &[&utf16(&user.to_uppercase()), &utf16(domain)])
}

// A DER value's content and what follows it.
fn tlv(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let first = *data.get(1)? as usize;
    let (length, start) = match first {
        0..0x80 => (first, 2),
        _ => {
            let bytes = first & 0x7f;
            (data.get(2..2 + bytes)?.iter().fold(0, |length, byte| length << 8 | *byte as usize), 2 + bytes)
        }
    };
    Some((data.get(start..start + length)?, data.get(start + length..)?))
}

// RFC 5929's tls-server-end-point: the certificate hashed as it is signed, at least with SHA-256.
pub fn end_point(certificate: &[u8]) -> Vec<u8> {
    const SHA384_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 12];
    const SHA512_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 13];
    const SHA384_ECDSA: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 3];
    const SHA512_ECDSA: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 4];
    let signed_with = || {
        let (_, after_tbs) = tlv(tlv(certificate)?.0)?;
        Some(tlv(tlv(after_tbs)?.0)?.0)
    };
    match signed_with() {
        Some(SHA384_RSA | SHA384_ECDSA) => Sha384::digest(certificate).to_vec(),
        Some(SHA512_RSA | SHA512_ECDSA) => Sha512::digest(certificate).to_vec(),
        _ => Sha256::digest(certificate).to_vec(),
    }
}

// The target info with the TLS channel's binding before its end, as Extended Protection asks.
fn bound(info: &[u8], certificate: &[u8]) -> Vec<u8> {
    let data = [b"tls-server-end-point:".as_slice(), &end_point(certificate)].concat();
    // gss_channel_bindings_struct without addresses.
    let hash = Md5::digest([&[0; 16][..], &(data.len() as u32).to_le_bytes(), &data].concat());
    let mut pairs = Vec::new();
    let mut rest = info;
    while let [a, b, c, d, tail @ ..] = rest {
        let (id, length) = (u16::from_le_bytes([*a, *b]), u16::from_le_bytes([*c, *d]) as usize);
        if id == 0 || tail.len() < length {
            break;
        }
        pairs.extend(&rest[..4 + length]);
        rest = &tail[length..];
    }
    [pairs, vec![0x0a, 0, 16, 0], hash.to_vec(), vec![0; 4]].concat()
}

// The NTLMv2 answer: its proof, then what it proves.
fn answer(key: &[u8; 16], challenge: &[u8; 8], client: &[u8; 8], time: u64, info: &[u8]) -> Vec<u8> {
    let blob = [&[1, 1, 0, 0, 0, 0, 0, 0][..], &time.to_le_bytes(), client, &[0; 4], info, &[0; 4]].concat();
    [&hmac_md5(key, &[challenge, &blob])[..], &blob].concat()
}

// 100 ns ticks since 1601, as Windows counts.
pub fn now() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (since.as_nanos() / 100) as u64 + 116_444_736_000_000_000
}

pub fn authenticate(
    username: &str,
    password: &str,
    server: &[u8],
    client: [u8; 8],
    time: u64,
    certificate: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let (challenge, info) = challenge(server)?;
    let info = certificate.map_or(info.clone(), |certificate| bound(&info, certificate));
    let key = ntowf(username, password);
    let nt = answer(&key, &challenge, &client, time, &info);
    let lm = [&hmac_md5(&key, &[&challenge, &client])[..], &client].concat();
    let (domain, user) = split(username);
    let fields = [lm, nt, utf16(domain), utf16(user), utf16("SIRONA"), Vec::new()];
    // Header, six (length, room, offset) fields, then the flags.
    let mut offset = 8 + 4 + 6 * 8 + 4;
    let mut message = [SIGNATURE, &3u32.to_le_bytes()].concat();
    for field in &fields {
        let length = field.len() as u16;
        message.extend([length.to_le_bytes(), length.to_le_bytes()].concat());
        message.extend((offset as u32).to_le_bytes());
        offset += field.len();
    }
    message.extend(FLAGS.to_le_bytes());
    fields.iter().for_each(|field| message.extend(field));
    Some(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
    }

    // MS-NLMP 4.2.4's example.
    #[test]
    fn answers_as_the_specification_shows() {
        assert_eq!(ntowf("Domain\\User", "Password").to_vec(), hex("0c868a403bfd7a93a3001ef22ef02e3f"));
        let info = hex("02000c0044006f006d00610069006e0001000c0053006500720076006500720000000000");
        let challenge = hex("0123456789abcdef").try_into().unwrap();
        let proof = answer(&ntowf("Domain\\User", "Password"), &challenge, &[0xaa; 8], 0, &info);
        assert_eq!(proof[..16].to_vec(), hex("68cd0ab851e51c96aabc927bebef6a1c"));
    }

    #[test]
    fn reads_the_challenge_and_lays_out_the_answer() {
        let info = b"\x02\x00\x02\x00D\x00\x00\x00\x00\x00";
        let mut server = [SIGNATURE, &2u32.to_le_bytes(), &[0; 12], &[7; 8], &[0; 8]].concat();
        server.extend([(info.len() as u16).to_le_bytes(), (info.len() as u16).to_le_bytes()].concat());
        server.extend(56u32.to_le_bytes());
        server.extend([0; 8]);
        server.extend(info);
        assert_eq!(challenge(&server), Some(([7; 8], info.to_vec())));
        let message = authenticate("ada@example.com", "secret", &server, [1; 8], 0, None).unwrap();
        let user_at = u32::from_le_bytes(message[40..44].try_into().unwrap()) as usize;
        assert_eq!(&message[user_at..user_at + 30], utf16("ada@example.com"));
    }

    #[test]
    fn binds_to_the_certificate_before_the_info_ends() {
        let info = b"\x02\x00\x02\x00D\x00\x00\x00\x00\x00";
        let with = bound(info, b"not DER");
        assert_eq!(&with[..6], &info[..6]);
        assert_eq!(&with[6..10], [0x0a, 0, 16, 0]);
        assert_eq!(&with[26..], [0; 4]);
        // SEQUENCE { SEQUENCE {}, SEQUENCE { sha384WithRSA } }
        let mut certificate = vec![0x30, 15, 0x30, 0, 0x30, 11, 0x06, 9];
        certificate.extend([0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 12]);
        assert_eq!(end_point(&certificate).len(), 48);
        assert_eq!(end_point(b"x").len(), 32);
    }
}
