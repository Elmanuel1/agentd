//! `user_profiles` (V39).

diesel::table! {
    user_profiles (org_id, user_profile_id) {
        org_id -> Text,
        user_profile_id -> Text,
        name -> Nullable<Text>,
        created_at -> Timestamptz,
        doc -> Jsonb,
    }
}
