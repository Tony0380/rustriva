//! Authorization for the local two-replica experiment. The trusted caller
//! supplies the active profile and independently resolves both replicas.

use std::{fmt, num::NonZeroU128, sync::Arc};

/// A persistent regular-profile identity supplied by trusted dispatch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ProfileId(NonZeroU128);

impl ProfileId {
    pub fn new(value: u128) -> Option<Self> {
        NonZeroU128::new(value).map(Self)
    }

    pub fn get(self) -> u128 {
        self.0.get()
    }
}

/// One local enrolled replica. The numeric value carries no credentials.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ReplicaId(NonZeroU128);

impl ReplicaId {
    pub fn new(value: u128) -> Option<Self> {
        NonZeroU128::new(value).map(Self)
    }

    pub fn get(self) -> u128 {
        self.0.get()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Regular(ProfileId),
    Private,
    Agent,
}

/// An enrollment record from a single trusted storage authority. Each member
/// can be revoked once. The pair is fixed for the lifetime of the record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Membership {
    profile: ProfileId,
    peers: [ReplicaId; 2],
    epoch: u64,
    revoked: [bool; 2],
}

impl Membership {
    pub fn new(profile: ProfileId, peers: [ReplicaId; 2]) -> Result<Self, Denial> {
        Self::restore(profile, peers, 1, [false; 2])
    }

    /// Validate the shape of the record read from trusted storage. The reader
    /// must establish ownership and that this is the current durable record.
    pub fn restore(
        profile: ProfileId,
        peers: [ReplicaId; 2],
        epoch: u64,
        revoked: [bool; 2],
    ) -> Result<Self, Denial> {
        let expected = 1 + u64::from(revoked[0]) + u64::from(revoked[1]);
        if peers[0] == peers[1] || epoch != expected {
            return Err(Denial::InvalidMembership);
        }
        Ok(Self {
            profile,
            peers,
            epoch,
            revoked,
        })
    }

    pub fn profile(self) -> ProfileId {
        self.profile
    }

    pub fn peers(self) -> [ReplicaId; 2] {
        self.peers
    }

    pub fn epoch(self) -> u64 {
        self.epoch
    }

    pub fn revoked(self) -> [bool; 2] {
        self.revoked
    }

    fn check_origin(self, origin: Origin) -> Result<(), Denial> {
        match origin {
            Origin::Regular(profile) if profile == self.profile => Ok(()),
            Origin::Regular(_) => Err(Denial::WrongProfile),
            Origin::Private | Origin::Agent => Err(Denial::TemporaryOrigin),
        }
    }

    fn index(self, replica: ReplicaId) -> Result<usize, Denial> {
        self.peers
            .iter()
            .position(|&peer| peer == replica)
            .ok_or(Denial::InvalidPair)
    }

    fn check_pair(self, source: ReplicaId, destination: ReplicaId) -> Result<(), Denial> {
        if source == destination {
            return Err(Denial::InvalidPair);
        }
        let from = self.index(source)?;
        let to = self.index(destination)?;
        if self.revoked[from] || self.revoked[to] {
            return Err(Denial::MemberRevoked);
        }
        Ok(())
    }
}

/// A process-local gate. Only a trusted writer should own one for an active
/// membership. Replace it when switching profiles or reopening storage.
pub struct Gate {
    membership: Membership,
    instance: Arc<()>,
}

/// An opaque authorization for one direction of the enrolled pair. Callers
/// must validate it again on the serialized path that publishes effects.
pub struct Permit {
    instance: Arc<()>,
    epoch: u64,
    source: ReplicaId,
    destination: ReplicaId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial {
    InvalidMembership,
    WrongProfile,
    TemporaryOrigin,
    InvalidPair,
    InvalidAuthor,
    MemberRevoked,
    StalePermit,
}

impl fmt::Display for Denial {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMembership => out.write_str("Invalid replica membership."),
            Self::WrongProfile => out.write_str("The replica belongs to another profile."),
            Self::TemporaryOrigin => out.write_str("Replication requires a regular profile."),
            Self::InvalidPair => out.write_str("Invalid replica direction."),
            Self::InvalidAuthor => out.write_str("The operation author differs from its source."),
            Self::MemberRevoked => out.write_str("Replica membership was revoked."),
            Self::StalePermit => out.write_str("The replica authorization expired."),
        }
    }
}

impl std::error::Error for Denial {}

impl Gate {
    pub fn new(membership: Membership) -> Self {
        Self {
            membership,
            instance: Arc::new(()),
        }
    }

    pub fn membership(&self) -> Membership {
        self.membership
    }

    pub fn grant(
        &self,
        origin: Origin,
        source: ReplicaId,
        destination: ReplicaId,
    ) -> Result<Permit, Denial> {
        self.membership.check_origin(origin)?;
        self.membership.check_pair(source, destination)?;
        Ok(Permit {
            instance: Arc::clone(&self.instance),
            epoch: self.membership.epoch,
            source,
            destination,
        })
    }

    /// Check the current trusted dispatch context before durable mutation.
    /// The writer must also validate the operation and its retry identity.
    pub fn verify(
        &self,
        permit: &Permit,
        origin: Origin,
        source: ReplicaId,
        destination: ReplicaId,
    ) -> Result<(), Denial> {
        self.membership.check_origin(origin)?;
        if !Arc::ptr_eq(&self.instance, &permit.instance) || permit.epoch != self.membership.epoch {
            return Err(Denial::StalePermit);
        }
        if (source, destination) != (permit.source, permit.destination) {
            return Err(Denial::InvalidPair);
        }
        self.membership.check_pair(source, destination)
    }

    /// Validate a source-authored operation or an exact retry. Derive the
    /// source independently of the author reported by the operation.
    pub fn verify_author(
        &self,
        permit: &Permit,
        origin: Origin,
        source: ReplicaId,
        destination: ReplicaId,
        author: ReplicaId,
    ) -> Result<(), Denial> {
        self.verify(permit, origin, source, destination)?;
        if author != source {
            return Err(Denial::InvalidAuthor);
        }
        Ok(())
    }

    /// Revoke once. A repeated request keeps the same durable epoch. In a
    /// storage integration, serialize the change with publication and persist
    /// the updated membership before acknowledging it or accepting new work.
    pub fn revoke(&mut self, origin: Origin, replica: ReplicaId) -> Result<(), Denial> {
        self.membership.check_origin(origin)?;
        let index = self.membership.index(replica)?;
        if !self.membership.revoked[index] {
            self.membership.revoked[index] = true;
            self.membership.epoch += 1;
        }
        Ok(())
    }
}
