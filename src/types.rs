//! Small shared types.
use serde::{Deserialize,Serialize};
use crate::i18n::Strings;
#[derive(Clone,Copy,PartialEq,Eq,Debug,Serialize,Deserialize)] #[serde(rename_all="lowercase")] pub enum Kind { Video, Audio, Voice }
#[derive(Clone,Copy,PartialEq,Eq,Debug)] pub enum Quality { Hd, Max, Audio, Voice }
impl Quality {
 pub fn code(self)-> &'static str { match self {Self::Hd=>"hd",Self::Max=>"max",Self::Audio=>"audio",Self::Voice=>"voice"} }
 pub fn parse(c:&str)->Option<Self>{match c {"hd"=>Some(Self::Hd),"max"=>Some(Self::Max),"audio"=>Some(Self::Audio),"voice"=>Some(Self::Voice),_=>match c.parse::<u32>().ok()? {144..=720=>Some(Self::Hd),721..=4320=>Some(Self::Max),_=>None}}}
 pub fn kind(self)->Kind{match self{Self::Audio=>Kind::Audio,Self::Voice=>Kind::Voice,_=>Kind::Video}}
 pub fn cap(self,cfg:&crate::config::Config)->Option<u32>{match self{Self::Hd=>Some(cfg.hd_height),Self::Max=>Some(cfg.max_height),_=>None}}
 pub fn label(self,t:&Strings)-> &'static str {match self{Self::Hd=>t.btn_hd,Self::Max=>t.btn_max,Self::Audio=>t.btn_audio,Self::Voice=>t.btn_voice}}
}
#[derive(Clone,Debug,PartialEq)] pub enum Stage {Queued,Waiting,Probing,Downloading{pct:Option<f32>,speed:Option<f64>,eta:Option<u64>},Processing,Transcoding{pct:Option<f32>},Photos,Uploading{total:u64}}
#[cfg(test)] mod tests {use super::*; #[test] fn quality_codes(){for (q,c) in [(Quality::Hd,"hd"),(Quality::Max,"max"),(Quality::Audio,"audio"),(Quality::Voice,"voice")]{assert_eq!(q.code(),c);assert_eq!(Quality::parse(c),Some(q));} assert_eq!(Quality::parse("720"),Some(Quality::Hd));assert_eq!(Quality::parse("1080"),Some(Quality::Max));assert_eq!(Quality::parse("99999"),None);assert_eq!(Quality::Voice.kind(),Kind::Voice);}}
