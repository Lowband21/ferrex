use super::{bytes, client, grant, id};
use crate::{
    channels::{ChannelCoverPick as Pick, ChannelCoverSlot as Slot},
    home::HomeArtworkCategory,
};
use ferrex_api_types::api::types::artwork::*;
use serde_json::json;

fn support() -> serde_json::Value {
    json!({"schema_version":1, "server_id":grant().server_id,
        "artwork":{"version":1,"source_metadata_version":1},
        "home":{"version":"future"}})
}

#[test]
fn artwork_support_and_image_origins_do_not_leak_across_services_or_grants() {
    let client = client();
    let mut doc = support();
    let covers = client.covers(200, None, &bytes(&doc)).unwrap().unwrap();
    doc["artwork"]["source_metadata_version"] = json!(2);
    assert!(client.covers(200, None, &bytes(&doc)).unwrap().is_none());
    doc["server_id"] = json!(id(0x12231));
    assert!(client.covers(200, None, &bytes(&doc)).is_err());
    assert!(covers.read("../channel").is_err());
    let channel = id(122).to_string();
    let read = covers.read(&channel).unwrap();
    assert!(read.read_only);
    assert_eq!(read.path, format!("/api/v1/artwork/channel/{channel}"));

    let mut art = ArtworkPresentation {
        revision: 7,
        poster: Some(ArtworkVariant {
            iid: id(2),
            origin: ArtworkOrigin::Uploaded,
            crop: ArtworkCrop {
                x: 500,
                y: 50,
                width: 8123,
                height: 7500,
            },
            image_source: Some(ArtworkImageSource::AttachedBlob),
        }),
        backdrop: Some(ArtworkVariant {
            iid: id(4),
            origin: ArtworkOrigin::Automatic,
            crop: Default::default(),
            image_source: Some(ArtworkImageSource::Catalog {
                category: ArtworkImageCategory::Poster,
            }),
        }),
        thumbnail: None,
    };
    let cover = covers.decode(&channel, 200, None, &bytes(&art)).unwrap();
    assert!(cover.customized(Slot::Poster));
    assert!(!cover.customized(Slot::Backdrop));
    assert_eq!(
        cover.image(Slot::Backdrop).unwrap().category,
        Some(HomeArtworkCategory::Poster)
    );
    assert_eq!(cover.image(Slot::Poster).unwrap().x, 500);
    let put = cover
        .save(
            &grant(),
            &id(9).to_string(),
            Slot::Thumbnail,
            Some(Pick::Image {
                iid: id(3).to_string(),
                crop: Default::default(),
            }),
        )
        .unwrap();
    assert!(!put.read_only);
    assert_eq!(put.path, read.path);
    let edit: UpdateArtworkRequest =
        serde_json::from_slice(put.body.as_deref().unwrap()).unwrap();
    assert_eq!(edit.expected_revision, 7);
    assert_eq!(edit.command_id, id(9));
    assert_eq!(
        edit.poster,
        Some(ArtworkOverride {
            source: ArtworkSelection::Existing { iid: id(2) },
            crop: art.poster.as_ref().unwrap().crop
        })
    );
    assert!(
        edit.backdrop.is_none(),
        "an automatic suggestion must not be pinned"
    );
    assert_eq!(
        edit.thumbnail.unwrap().source,
        ArtworkSelection::Existing { iid: id(3) }
    );
    assert!(cover.saved(200, None, &bytes(&art)).is_err());
    art.revision = 8;
    assert!(cover.saved(200, None, &bytes(&art)).is_ok());
    art.poster.as_mut().unwrap().crop.width = 9999;
    assert!(covers.decode(&channel, 200, None, &bytes(&art)).is_err());
    let mut other = grant();
    other.policy_revision += 1;
    assert!(
        cover
            .save(&other, &id(13).to_string(), Slot::Poster, None)
            .is_err()
    );
    assert!(cover.upload(&other, &id(13).to_string(), 25).is_err());
}

#[test]
fn a_photo_stage_is_bounded_single_dispatch_and_specific_to_this_operation() {
    let covers = client()
        .covers(200, None, &bytes(&support()))
        .unwrap()
        .unwrap();
    let cover = covers
        .decode(
            &id(12).to_string(),
            200,
            None,
            &bytes(&ArtworkPresentation::default()),
        )
        .unwrap();
    let upload = id(92).to_string();
    let req = cover.upload(&grant(), &upload, 122).unwrap();
    assert!(req.body.is_none() && !req.read_only);
    assert_eq!(req.path, format!("/api/v1/artwork/uploads/{upload}"));
    assert_eq!(req.path, cover.discard(&grant(), &upload).unwrap().path);
    assert!(cover.upload(&grant(), &upload, 0).is_err());
    assert!(
        cover
            .upload(&grant(), &upload, ARTWORK_MAX_UPLOAD_BYTES as u64 + 1)
            .is_err()
    );
    let body = bytes(
        &json!({"upload_id":upload,"iid":id(42),"width":1280,"height":720,
         "expires_at":"2026-12-20T19:00:00Z"}),
    );
    assert_eq!(
        cover.check_upload(&upload, 200, None, &body).unwrap(),
        id(42).to_string()
    );
    assert!(
        cover
            .check_upload(&id(93).to_string(), 200, None, &body)
            .is_err()
    );
    let choice = Pick::Photo {
        upload: upload.clone(),
        crop: ArtworkCrop {
            x: 1,
            ..Default::default()
        },
    };
    assert!(
        cover
            .save(&grant(), &id(8).to_string(), Slot::Backdrop, Some(choice))
            .is_err()
    );
    let put = cover
        .save(
            &grant(),
            &id(8).to_string(),
            Slot::Backdrop,
            Some(Pick::Photo {
                upload,
                crop: Default::default(),
            }),
        )
        .unwrap();
    let edit: UpdateArtworkRequest =
        serde_json::from_slice(put.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        edit.backdrop.unwrap().source,
        ArtworkSelection::Upload { upload_id: id(92) }
    );
}
