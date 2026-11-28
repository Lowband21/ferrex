//! Folder inventory monitoring and management endpoints

use ferrex_core::domain::content_access::AuthorizedCorpus;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
};
use chrono::{DateTime, Utc};
use ferrex_core::{
    database::traits::{FolderInventory, FolderProcessingStatus},
    domain::users::user::User,
    types::LibraryId,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use axum::Extension;

use crate::infra::app_state::AppState;

/// Query parameters for folder inventory listing
#[derive(Debug, Deserialize)]
pub struct FolderInventoryQuery {
    /// Page number (1-based)
    #[serde(default = "default_page")]
    pub page: u32,

    /// Items per page
    #[serde(default = "default_per_page")]
    pub per_page: u32,

    /// Filter by processing status
    pub status: Option<FolderProcessingStatus>,

    /// Search by path substring
    pub search: Option<String>,
}

fn default_page() -> u32 {
    1
}
fn default_per_page() -> u32 {
    50
}

/// Largest page size a folder inventory listing returns.
const MAX_PER_PAGE: u32 = 500;

/// One page of a listing, with the requested page and page size clamped so
/// out-of-range query values cannot underflow, overflow or divide by zero.
#[derive(Debug, Clone, Copy)]
struct PageWindow {
    page: u32,
    per_page: u32,
    skip: usize,
    total_pages: u32,
}

impl PageWindow {
    fn new(page: u32, per_page: u32, total_items: usize) -> Self {
        let page = page.max(1);
        let per_page = per_page.clamp(1, MAX_PER_PAGE);
        let skip = (page as usize - 1).saturating_mul(per_page as usize);
        let total_pages =
            u32::try_from(total_items.div_ceil(per_page as usize))
                .unwrap_or(u32::MAX)
                .max(1);
        Self {
            page,
            per_page,
            skip,
            total_pages,
        }
    }
}

/// Response for folder inventory listing
#[derive(Debug, Serialize)]
pub struct FolderInventoryResponse {
    pub folders: Vec<FolderInventoryItem>,
    pub pagination: PaginationInfo,
}

/// Individual folder inventory item
#[derive(Debug, Serialize)]
pub struct FolderInventoryItem {
    pub id: Uuid,
    pub folder_path: String,
    pub folder_type: String,
    pub processing_status: FolderProcessingStatus,
    pub last_processed_at: Option<DateTime<Utc>>,
    pub processing_error: Option<String>,
    pub total_files: i32,
    pub processed_files: i32,
    pub discovered_at: DateTime<Utc>,
    pub parent_folder_id: Option<Uuid>,
}

impl From<FolderInventory> for FolderInventoryItem {
    fn from(folder: FolderInventory) -> Self {
        Self {
            id: folder.id,
            folder_path: folder.folder_path,
            folder_type: format!("{:?}", folder.folder_type),
            processing_status: folder.processing_status,
            last_processed_at: folder.last_processed_at,
            processing_error: folder.processing_error,
            total_files: folder.total_files,
            processed_files: folder.processed_files,
            discovered_at: folder.discovered_at,
            parent_folder_id: folder.parent_folder_id,
        }
    }
}

/// Pagination information
#[derive(Debug, Serialize)]
pub struct PaginationInfo {
    pub current_page: u32,
    pub per_page: u32,
    pub total_items: usize,
    pub total_pages: u32,
}

/// Progress statistics for a library's scan
#[derive(Debug, Serialize)]
pub struct ScanProgressResponse {
    pub library_id: Uuid,
    pub total_folders: usize,
    pub pending_folders: usize,
    pub processing_folders: usize,
    pub completed_folders: usize,
    pub failed_folders: usize,
    pub total_files: i32,
    pub processed_files: i32,
    pub progress_percentage: f32,
    pub errors: Vec<FolderError>,
}

/// Folder error information
#[derive(Debug, Serialize)]
pub struct FolderError {
    pub folder_id: Uuid,
    pub folder_path: String,
    pub error: String,
    pub attempts: i32,
    pub next_retry_at: Option<DateTime<Utc>>,
}

/// Response for rescan trigger
#[derive(Debug, Serialize)]
pub struct RescanResponse {
    pub folder_id: Uuid,
    pub status: String,
    pub message: String,
}

/// GET /api/folders/inventory/{library_id}
///
/// List folders in a library with their scanning status
pub async fn get_folder_inventory(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(library_id): Path<Uuid>, // TODO: Pass LibraryID all the way through
    Query(params): Query<FolderInventoryQuery>,
    Extension(_user): Extension<User>,
) -> Result<Json<FolderInventoryResponse>, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    // Fetch all folders for the library
    let all_folders = state
        .unit_of_work()
        .folder_inventory
        .get_folder_inventory(LibraryId(library_id))
        .await
        .map_err(|e| {
            tracing::error!("Failed to get folder inventory: {:?}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Apply filters
    let mut filtered = all_folders;

    // Filter by status if provided
    if let Some(status) = params.status {
        filtered.retain(|f| f.processing_status == status);
    }

    // Filter by search term if provided
    if let Some(search) = &params.search {
        let search_lower = search.to_lowercase();
        filtered
            .retain(|f| f.folder_path.to_lowercase().contains(&search_lower));
    }

    // Calculate and apply pagination
    let total_items = filtered.len();
    let window = PageWindow::new(params.page, params.per_page, total_items);
    let paginated: Vec<FolderInventory> = filtered
        .into_iter()
        .skip(window.skip)
        .take(window.per_page as usize)
        .collect();

    // Convert to response items
    let folders: Vec<FolderInventoryItem> = paginated
        .into_iter()
        .map(FolderInventoryItem::from)
        .collect();

    let response = FolderInventoryResponse {
        folders,
        pagination: PaginationInfo {
            current_page: window.page,
            per_page: window.per_page,
            total_items,
            total_pages: window.total_pages,
        },
    };

    Ok(Json(response))
}

/// GET /api/folders/progress/{library_id}
///
/// Get scan progress statistics for a library
pub async fn get_scan_progress(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(library_id): Path<Uuid>,
    Extension(_user): Extension<User>,
) -> Result<Json<ScanProgressResponse>, StatusCode> {
    if !corpus.permits_library(LibraryId(library_id)) {
        return Err(StatusCode::NOT_FOUND);
    }

    // Fetch all folders for the library
    let folders = state
        .unit_of_work()
        .folder_inventory
        .get_folder_inventory(LibraryId(library_id))
        .await
        .map_err(|e| {
            tracing::error!("Failed to get folder inventory: {:?}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    // Calculate statistics
    let total_folders = folders.len();
    let mut pending_folders = 0;
    let mut processing_folders = 0;
    let mut completed_folders = 0;
    let mut failed_folders = 0;
    let mut total_files = 0i32;
    let mut processed_files = 0i32;
    let mut errors = Vec::new();

    for folder in &folders {
        total_files += folder.total_files;
        processed_files += folder.processed_files;

        match folder.processing_status {
            FolderProcessingStatus::Pending => pending_folders += 1,
            FolderProcessingStatus::Queued => pending_folders += 1, // Count queued as pending
            FolderProcessingStatus::Processing => processing_folders += 1,
            FolderProcessingStatus::Completed => completed_folders += 1,
            FolderProcessingStatus::Failed => {
                failed_folders += 1;
                if let Some(error) = &folder.processing_error {
                    errors.push(FolderError {
                        folder_id: folder.id,
                        folder_path: folder.folder_path.clone(),
                        error: error.clone(),
                        attempts: folder.processing_attempts,
                        next_retry_at: folder.next_retry_at,
                    });
                }
            }
            FolderProcessingStatus::Skipped => {
                // Count skipped as completed for progress purposes
                completed_folders += 1;
            }
        }
    }

    // Calculate progress percentage
    let progress_percentage = if total_folders > 0 {
        (completed_folders as f32 / total_folders as f32) * 100.0
    } else {
        0.0
    };

    let response = ScanProgressResponse {
        library_id,
        total_folders,
        pending_folders,
        processing_folders,
        completed_folders,
        failed_folders,
        total_files,
        processed_files,
        progress_percentage,
        errors,
    };

    Ok(Json(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_window_clamps_zero_page_and_page_size() {
        let window = PageWindow::new(0, 0, 3);
        assert_eq!(window.page, 1);
        assert_eq!(window.per_page, 1);
        assert_eq!(window.skip, 0);
        assert_eq!(window.total_pages, 3);

        assert_eq!(PageWindow::new(0, 0, 0).total_pages, 1);
    }

    #[test]
    fn page_window_caps_page_size_and_far_pages() {
        let window = PageWindow::new(1, u32::MAX, 1_001);
        assert_eq!(window.per_page, MAX_PER_PAGE);
        assert_eq!(window.total_pages, 3);

        let far = PageWindow::new(u32::MAX, u32::MAX, 10);
        assert_eq!(far.page, u32::MAX);
        assert!(far.skip >= 10);
    }
}
