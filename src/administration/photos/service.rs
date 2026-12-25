use super::{
    AdminPhotoError, AdminPhotoPage, AdminPhotoStore, OUTBOX_LOCK_STALE_MINUTES,
    PHOTO_PROCESSING_STALE_MINUTES, PhotoReconciliationFilter, ReconciliationResult,
};
use crate::identity::admin_role::AdminRole;
use crate::moderation::domain::PageCursor;
use crate::shared::cursor;
use crate::shared::{
    clock::Clock,
    text::{FREE_TEXT_MAX_CHARS, javascript_trim},
};
use chrono::TimeDelta;
use std::sync::Arc;
use uuid::Uuid;
#[derive(Clone)]
pub struct AdminPhotoService {
    store: Arc<dyn AdminPhotoStore>,
    clock: Arc<dyn Clock>,
}

impl AdminPhotoService {
    pub fn new(store: Arc<dyn AdminPhotoStore>, clock: Arc<dyn Clock>) -> Self {
        Self { store, clock }
    }

    pub async fn list(
        &self,
        filter: PhotoReconciliationFilter,
        limit: u32,
        offset: u32,
        raw_cursor: Option<&str>,
    ) -> Result<AdminPhotoPage, AdminPhotoError> {
        if !(1..=100).contains(&limit)
            || (raw_cursor.is_some_and(|value| !value.is_empty()) && offset != 0)
        {
            return Err(AdminPhotoError::InvalidRequest);
        }
        let cursor = decode_cursor(raw_cursor)?;
        let stale_before = self
            .clock
            .now()
            .checked_sub_signed(TimeDelta::minutes(PHOTO_PROCESSING_STALE_MINUTES))
            .ok_or(crate::infra::postgres::DatabaseError::QueryFailed)?;
        let rows = self
            .store
            .list(
                filter,
                stale_before,
                limit
                    .checked_add(1)
                    .ok_or(AdminPhotoError::InvalidRequest)?,
                offset,
                cursor,
            )
            .await?;
        let photos = rows
            .iter()
            .take(limit as usize)
            .map(|row| row.item.clone())
            .collect();
        let next_cursor = cursor::next(&rows, limit, |row| (&row.cursor_at, row.item.photo_id))
            .map_err(|_| AdminPhotoError::InvalidCursor)?;
        Ok(AdminPhotoPage {
            photos,
            next_cursor,
        })
    }

    pub async fn reconcile(
        &self,
        photo_id: Uuid,
        raw_reason: &str,
        admin_id: Uuid,
        admin_role: AdminRole,
    ) -> Result<(), AdminPhotoError> {
        let reason = normalize_admin_reason(
            admin_role.audit_reason(raw_reason, "Superadmin photo reconciliation"),
        )?;
        let now = self.clock.now();
        match self
            .store
            .reconcile(
                photo_id,
                now.checked_sub_signed(TimeDelta::minutes(PHOTO_PROCESSING_STALE_MINUTES))
                    .ok_or(crate::infra::postgres::DatabaseError::QueryFailed)?,
                now.checked_sub_signed(TimeDelta::minutes(OUTBOX_LOCK_STALE_MINUTES))
                    .ok_or(crate::infra::postgres::DatabaseError::QueryFailed)?,
                admin_id,
                admin_role,
                reason,
            )
            .await?
        {
            ReconciliationResult::Queued => Ok(()),
            ReconciliationResult::NotFound => Err(AdminPhotoError::NotFound),
            ReconciliationResult::NotActionable => Err(AdminPhotoError::NotActionable),
            ReconciliationResult::AlreadyProcessing => Err(AdminPhotoError::AlreadyProcessing),
        }
    }
}

fn normalize_admin_reason(value: &str) -> Result<String, AdminPhotoError> {
    let reason = javascript_trim(value).to_owned();
    if !(3..=FREE_TEXT_MAX_CHARS).contains(&reason.chars().count()) {
        return Err(AdminPhotoError::InvalidRequest);
    }
    Ok(reason)
}

fn decode_cursor(value: Option<&str>) -> Result<Option<PageCursor>, AdminPhotoError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if value.encode_utf16().count() > 512 {
        return Err(AdminPhotoError::InvalidRequest);
    }
    let (at, id) = cursor::decode_page(value).ok_or(AdminPhotoError::InvalidCursor)?;
    Ok(Some(PageCursor { at, id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_and_bounds_operator_reasons() {
        assert_eq!(
            normalize_admin_reason("  Incident confirmé  "),
            Ok("Incident confirmé".to_owned())
        );
        assert_eq!(
            normalize_admin_reason(" x "),
            Err(AdminPhotoError::InvalidRequest)
        );
    }
}
