//! Story domain vocabulary (DEC-006): registered roles, stable identity.

use nie_domain::{MembershipRole, Story, StoryId};
use uuid::Uuid;

#[test]
fn membership_role_must_be_registered() {
    // The registry is exactly DEC-006's five roles; free text is refused.
    let names: Vec<&str> = MembershipRole::ALL.iter().map(|r| r.as_str()).collect();
    assert_eq!(
        names,
        ["primary", "frame", "embedded", "parallel", "excerpt"]
    );
    for role in MembershipRole::ALL {
        assert_eq!(MembershipRole::parse(role.as_str()), Some(role));
    }
    assert_eq!(MembershipRole::parse("hero"), None);
    assert_eq!(MembershipRole::parse(""), None);
    assert_eq!(MembershipRole::parse("Primary"), None);
}

#[test]
fn story_label_is_not_identity() {
    let id = StoryId::from_uuid(Uuid::from_u128(3));
    let mut story = Story::new(id, "کاتب", None, 100).unwrap();
    story.rename("نام تازه", 200).unwrap();
    assert_eq!(story.id(), id);
    assert_eq!(story.label(), "نام تازه");
    assert!(Story::new(id, "   ", None, 100).is_err());
    assert!(story.rename("", 300).is_err());
}
