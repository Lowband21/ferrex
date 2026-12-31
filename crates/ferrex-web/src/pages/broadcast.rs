//! Source and disk administration. Submitted addresses never come back.
use super::Parts;
use crate::{
    bench::Bench,
    controls::{Field, action, switch},
};
use dioxus::prelude::*;
use ferrex_console::{
    broadcast::{Action, Line},
    desk::Message,
};

pub(super) fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let rows=desk.broadcast.lines().into_iter().enumerate().map(|(i,row)|{
        match row{
            Line::Heading(words)=>rsx!{h3{"{words}"}},
            Line::Note(words)=>rsx!{p{class:"dim","{words}"}},
            Line::Problem(words)=>rsx!{p{class:"problem",role:"status","{words}"}},
            Line::Buttons(list)=>{
                let items=list.into_iter().map(|button|{
                    let control=action(button.title).off(button.disabled);
                    let control=if button.danger{control.danger()}else if button.lead{control.lead()}else{control};
                    control.on_press(Message::Broadcast(button.action)).view(bench)
                });
                rsx!{ div{class:"group",style:"flex-wrap:wrap; gap:8px", {items}}}
            }
            Line::Switch(name,on,edit)=>{
                let control=switch(&name,on,false,move |_|bench.act(Message::Broadcast(edit.clone())));
                rsx!{ div{key:"toggle-{i}",class:"group",style:"justify-content:space-between; gap:12px",
                    span{"{name}"}{control}
                }}
            }
            Line::Input(form,key)=>{
                let id=format!("live-{key:?}");
                let name=key.label();
                let field=Field{id:id.clone(),name:name.to_owned(),text:form.get(key).to_owned(),placeholder:form.hint(key).to_owned(),
                    secret:key.secret(),shown:desk.revealed.as_deref()==Some(id.as_str()),..Field::default()};
                let field=field.view(move|text|bench.act(Message::Broadcast(Action::Input(key,text))),None,None);
                rsx!{div{key:"{id}",class:"connection-blank",label{r#for:"{id}","{name}"}{field}}}
            }
        }
    });
    Parts::new(rsx! {
        div{class:"scroll form",div{style:"display:grid; gap:14px; max-width:720px; padding:20px; width:100%; box-sizing:border-box", {rows}}}
    })
}
