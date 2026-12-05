//! Plan one atomic linked trim. Concrete one-track steps are recorded for replay;
//! old trim records without linked steps retain their original one-track meaning.
use crate::error::codes;
use crate::linked_media::{LinkedIndex, LinkedMedia};
use crate::{Clip, CutError, InverseOp, OpEffect, Project, TrackKind};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct ClipArgs {
    clip: String,
    by_ms: i64,
}
#[derive(Deserialize)]
struct RollArgs {
    track: String,
    at_ms: u64,
    by_ms: i64,
}

fn run(project: &mut Project, verb: &str, args: &Value) -> Result<Vec<crate::OpEffect>, CutError> {
    match verb {
        "edit.slip" => {
            let a: ClipArgs = serde_json::from_value(args.clone())?;
            crate::trim_edit::slip(project, &a.clip, a.by_ms)
        }
        "edit.slide_edit" => {
            let a: ClipArgs = serde_json::from_value(args.clone())?;
            crate::trim_edit::slide_edit(project, &a.clip, a.by_ms)
        }
        "edit.roll" => {
            let a: RollArgs = serde_json::from_value(args.clone())?;
            crate::trim_edit::roll(project, &a.track, a.at_ms, a.by_ms)
        }
        _ => unreachable!("only the three trim modes use this planner"),
    }
}

fn shape_error(verb: &str) -> CutError {
    CutError::new(codes::GUARDRAIL,
        "The linked sound cannot follow this edit because its neighboring clips do not match the picture.",
        format!("{verb} needs matching linked neighbors to preserve the shared cut and total length"))
        .with_suggested_action("Align the linked clips and their neighbors first, or pass linked:false to deliberately edit one half.")
}

pub(crate) struct Plan {
    pub steps: Vec<InverseOp>,
    pub status: OpEffect,
}

fn finish(project: &Project, ids: &[&str], steps: Vec<InverseOp>, links: &[LinkedMedia]) -> Plan {
    let notice = if links.is_empty() {
        let (track, _) = project.find_clip(ids[0]).expect("validated clip");
        let (part, partner) =
            if project.track(track).expect("validated track").kind == TrackKind::Audio {
                ("sound", "picture")
            } else {
                ("picture", "sound")
            };
        Some(format!("Only the {part} was edited. No matching linked {partner} was found. Undo and align the picture and sound if they should move together."))
    } else {
        None
    };
    Plan {
        steps,
        status: crate::edit::fx(
            None,
            json!({"linked_trim_status": {
                "linked_applied": !links.is_empty(),
                "linked_clips": links.iter().map(|l| json!({"clip":l.clip,"track":l.track})).collect::<Vec<_>>(),
                "notice": notice,
            }}),
        ),
    }
}

pub(crate) fn plan(project: &Project, verb: &str, args: &Value) -> Result<Plan, CutError> {
    // Validate the primary operation before looking up its affected clips.
    let mut next = project.clone();
    let effects = run(&mut next, verb, args)?;
    let detail = &effects[0].detail;
    let mut ids = Vec::new();
    if verb != "edit.slip" {
        ids.push(detail["left"]["clip_id"].as_str().unwrap());
    }
    if verb != "edit.roll" {
        ids.push(args["clip"].as_str().unwrap());
    }
    if verb != "edit.slip" {
        ids.push(detail["right"]["clip_id"].as_str().unwrap());
    }
    let index = LinkedIndex::new(project);
    let links = ids
        .iter()
        .map(|id| index.resolve(project, id, verb))
        .collect::<Result<Vec<_>, _>>()?;
    let mut primary_args = args.clone();
    primary_args["linked"] = json!(false);
    let mut steps = vec![InverseOp {
        verb: verb.into(),
        args: primary_args,
    }];
    if links.iter().all(Option::is_none) {
        return Ok(finish(project, &ids, steps, &[]));
    }
    // A roll/slide of a partially matched group must never move unrelated sound.
    let links: Vec<LinkedMedia> = links
        .into_iter()
        .collect::<Option<_>>()
        .ok_or_else(|| shape_error(verb))?;
    let linked_track = &links[0].track;
    let track = project.track(linked_track).expect("resolved track exists");
    let positions = links
        .iter()
        .map(|link| {
            if &link.track != linked_track {
                return None;
            }
            track
                .clips
                .iter()
                .position(|c| c.id() == Some(link.clip.as_str()))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| shape_error(verb))?;
    if !positions.windows(2).all(|pair| pair[1] == pair[0] + 1) {
        return Err(shape_error(verb));
    }
    let mut partner_args = steps[0].args.clone();
    match verb {
        "edit.roll" => {
            let at_ms: u64 = track.clips[..=positions[0]]
                .iter()
                .map(Clip::timeline_duration_ms)
                .sum();
            partner_args["track"] = json!(linked_track);
            partner_args["at_ms"] = json!(at_ms);
        }
        "edit.slip" => partner_args["clip"] = json!(links[0].clip),
        "edit.slide_edit" => partner_args["clip"] = json!(links[1].clip),
        _ => unreachable!(),
    }
    run(&mut next, verb, &partner_args)?;
    let after = LinkedIndex::new(&next);
    for (id, link) in ids.iter().zip(&links) {
        if after.span(id) != after.span(&link.clip) {
            return Err(shape_error(verb));
        }
    }
    steps.push(InverseOp {
        verb: verb.into(),
        args: partner_args,
    });
    Ok(finish(project, &ids, steps, &links))
}
