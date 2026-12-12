// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Why something was refused. The reasons are for the person or program that sent it: a key
//! upload names what is wrong with the key, a message upload what is wrong with the message.

/// Why a key is not a `p1` key.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KeyRefusal {
    #[error("the key is larger than its profile allows (128 KiB for p1)")]
    TooLarge,
    #[error("the key is not OpenPGP binary packets: {0}")]
    Framing(&'static str),
    #[error("the key is not a version 6 OpenPGP key (RFC 9580)")]
    NotV6,
    #[error("the primary key is not SLH-DSA-SHAKE-256s (RFC 9980, algorithm 34)")]
    PrimaryAlgorithm,
    #[error("the encryption subkey is not ML-KEM-1024+X448 (RFC 9980, algorithm 36)")]
    SubkeyAlgorithm,
    #[error("the key must have exactly one encryption subkey")]
    SubkeyCount,
    #[error("a signature on the key is not a version 6 SLH-DSA-SHAKE-256s signature over SHA3-512")]
    SignatureAlgorithm,
    #[error("the key holds a packet a p1 key doesn't have")]
    UnexpectedPacket,
    #[error("a public key was expected and this holds a secret key, or the other way round")]
    WrongKind,
    #[error("the secret key is protected by a passphrase; a locked key must be held unprotected")]
    Protected,
    #[error("the key has a User ID, which a p1 key never holds")]
    UserId,
    #[error("the key has a User Attribute, which a p1 key never holds")]
    UserAttribute,
    #[error("the key could not be read")]
    Unreadable,
    #[error("a signature on the key, or the subkey's date, is not exactly what a p1 key has")]
    SignatureContent,
    #[error("a self-signature or the subkey binding does not verify")]
    BadSignature,
    #[error("the key must have exactly one direct-key self-signature and one subkey binding")]
    SignatureCount,
    #[error("the key or its subkey expires; a p1 key never does")]
    Expires,
    #[error("the key, a User ID or the subkey is revoked")]
    Revoked,
    #[error("the key's fingerprint is not the one expected")]
    WrongFingerprint,
    #[error("a trial encryption to the subkey failed")]
    TrialEncryption,
    #[error("the primary key's secret seeds don't give its public key")]
    PrimaryMismatch,
}

/// Why a message is not a v6 PKESK and SEIPD v2 message to the expected subkeys.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MessageRefusal {
    #[error("the message is not OpenPGP binary packets: {0}")]
    Framing(&'static str),
    #[error("the message has no session key packet")]
    NoSessionKey,
    #[error("a session key packet is not version 6")]
    PkeskVersion,
    #[error("a session key packet has an anonymous recipient")]
    AnonymousRecipient,
    #[error("a session key packet is not to one of the mailbox's own subkeys")]
    UnknownRecipient,
    #[error("a session key packet is not ML-KEM-1024+X448 (RFC 9980, algorithm 36)")]
    PkeskAlgorithm,
    #[error("the message has a password-encrypted session key packet")]
    Skesk,
    #[error("the message has a padding or marker packet")]
    PaddingOrMarker,
    #[error("the encrypted data is not a version 2 SEIPD packet")]
    NotSeipdV2,
    #[error("the encrypted data is not AES-256 with OCB")]
    Cipher,
    #[error("the encrypted data's chunk size is over 4 MiB (RFC 9580 §5.13.2)")]
    ChunkSize,
    #[error("the message has a packet other than session keys and one encrypted data packet")]
    UnexpectedPacket,
    #[error("the message has more than 64 session key packets")]
    TooManyRecipients,
    #[error("the message has something after its encrypted data packet")]
    Trailing,
    #[error("the message has no encrypted data packet")]
    NoData,
}

/// What can go wrong outside a key or message check.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Key(#[from] KeyRefusal),
    #[error(transparent)]
    Message(#[from] MessageRefusal),
    #[error("the message could not be decrypted")]
    Decrypt,
    #[error("the decrypted message is not plain literal data")]
    NotLiteral,
    #[error("the message or lock is larger than allowed")]
    TooLarge,
    #[error("the lock is not in a format this version reads: {0}")]
    LockFormat(&'static str),
    #[error("the lock is version {0}, and only version 1 is read")]
    LockVersion(u8),
    #[error("the lock's profile is not one this version knows")]
    LockProfile,
    #[error("the lock is for another kind, mailbox, generation, recipient or key")]
    LockMismatch,
    #[error("the lock's signer is not accepted")]
    LockSigner,
    #[error("the lock's signature does not verify")]
    LockSignature,
    #[error("the lock does not open with this secret")]
    LockOpen,
    #[error("the Argon2id parameters are out of range")]
    Argon2Params,
    #[error("the address is empty or longer than 320 bytes")]
    Address,
    #[error("the recovery verifier is not well formed")]
    VerifierFormat,
    #[error("the recovery signature does not verify")]
    VerifierSignature,
    #[error("the key, message or lock could not be made: {0}")]
    Write(String),
}
