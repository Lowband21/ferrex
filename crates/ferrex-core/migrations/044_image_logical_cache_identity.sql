-- Encoded dimensions do not identify a logical image request. Original and a
-- standard TMDB tier may have identical pixels, and a requested tier can be
-- returned smaller than its nominal width. Preserve all existing rows/bytes;
-- the existing unique cache_key identifies each logical variant instead.
ALTER TABLE cached_images DROP CONSTRAINT cached_images_image_id_width_key;
