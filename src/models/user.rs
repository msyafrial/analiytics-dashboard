use laravel::auth::{Authenticatable, RememberToken, policy};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum UserRole {
    Admin,
    #[default]
    Engineer,
}

impl UserRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Engineer => "engineer",
        }
    }

    pub const fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }
}

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub email_verified_at: Option<Timestamp>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[default]
    pub role: UserRole,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

pub struct FleetPolicy;

#[policy]
impl FleetPolicy {
    pub fn view_telemetry(_user: &User) -> bool {
        true
    }

    pub fn manage_brokers(user: &User) -> bool {
        user.role.is_admin()
    }

    pub fn manage_gateways(user: &User) -> bool {
        user.role.is_admin()
    }

    pub fn send_reboot(user: &User) -> bool {
        user.role.is_admin()
    }

    pub fn send_operational_cmd(_user: &User) -> bool {
        true
    }
}
