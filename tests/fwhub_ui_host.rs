// SPDX-License-Identifier: MIT
#[path="../apps/fwhub/ui.rs"]mod ui;
#[path="../kit/encoders.rs"]mod encoders;
fn snapshot(screen: &mut ui::Screen, name: &str) -> Vec<u16> {
 let mut pixels=vec![0u16;240*240];
 screen.draw(|y,b|{for x in 0..240 {pixels[y as usize*240+x]=u16::from_be_bytes([b[2*x],b[2*x+1]]);}});
 let mut file=b"P6\n240 240\n255\n".to_vec();
 for &c in &pixels {file.extend([((c>>11)*255/31)as u8,(((c>>5)&63)*255/63)as u8,((c&31)*255/31)as u8]);}
 std::fs::write(format!("build/host/fwhub-{name}.ppm"),file).unwrap();pixels
}
fn main(){
 let mut screen=ui::Screen::new();screen.clear(b"M-DECK");screen.set(1,ui::DIM,b"POPULAR / FM-1");screen.set(2,ui::DIM,b"1250 HUB INSTALLS");screen.cards();
 for (r,name,author,badge)in [(3,b"SLOOP" as &[u8],b"ISOD89" as &[u8],b"SAVED TO SD" as &[u8]),(6,b"LOOM-8",b"CHARLES VESTAL",b"GROOVEBOX"),(9,b"OPTIMIST",b"W0TS",b"UPDATE AVAILABLE")]{screen.set(r,if r==3{ui::MINT}else{ui::TEXT},name);screen.set(r+1,ui::DIM,author);screen.set(r+2,ui::MINT,badge);}
 screen.set(12,ui::CYAN,b"F3 SEARCH   G3 CATEGORY   A3 SORT");screen.set(14,ui::DIM,b"ALGO SCROLL / PRESET GO-BACK");let mut pixels=vec![0u8;240*240*3];let mut calls=0;
 screen.draw(|y,b|{assert!(y<240);assert_eq!(b.len(),480);calls+=1;for x in 0..240{let c=u16::from_be_bytes([b[2*x],b[2*x+1]]);let p=(y as usize*240+x)*3;pixels[p]=((c>>11)*255/31)as u8;pixels[p+1]=(((c>>5)&63)*255/63)as u8;pixels[p+2]=((c&31)*255/31)as u8;}});assert_eq!(calls,240);
 let mut file=b"P6\n240 240\n255\n".to_vec();file.extend(pixels);std::fs::write("build/host/fwhub-ui.ppm",file).unwrap();
 // An unchanged page sends no pixels; moving the highlight redraws both complete cards.
 let mut unchanged=0;screen.draw(|_,_|unchanged+=1);assert_eq!(unchanged,0);
 screen.set(3,ui::TEXT,b"SLOOP");screen.set(6,ui::MINT,b"LOOM-8");
 let mut changed=Vec::new();screen.draw(|y,_|changed.push(y));
 assert_eq!(changed.len(),96);assert_eq!(changed.first(),Some(&48));assert_eq!(changed.last(),Some(&143));
 let mut unchanged=0;screen.draw(|_,_|unchanged+=1);assert_eq!(unchanged,0);
 let mut menu=ui::Screen::new();menu.clear(b"MENU");menu.menu();menu.set(2,ui::MINT,b"BROWSE");
 let mut text_rows=Vec::new();menu.draw(|y,b|{if (32..64).contains(&y) && (22..100).any(|x|u16::from_be_bytes([b[x*2],b[x*2+1]])==ui::TEXT){text_rows.push(y);}});
 assert_eq!(text_rows.first(),Some(&44));assert_eq!(text_rows.last(),Some(&50));
 let mut unchanged=0;menu.draw(|_,_|unchanged+=1);assert_eq!(unchanged,0);
 menu.set(2,ui::TEXT,b"BROWSE");let mut redraw=0;menu.draw(|_,_|redraw+=1);assert_eq!(redraw,32);
 let mut detail=ui::Screen::new();detail.clear(b"");
 detail.paragraph(0,ui::TEXT,b"A FIRMWARE WITH A VERY LONG TITLE",18,2,true);
 detail.set(2,ui::DIM,b"CHARLES VESTAL / MAKER");detail.set(3,ui::CYAN,b"VERSION 2.4.1");
 detail.paragraph(4,ui::DIM,b"A rich synthesizer with evolving textures and playable controls. This description wraps at words and stays separate from selectable actions below.",36,4,false);
 detail.set(8,ui::CYAN,b"ON SD / UPDATE AVAILABLE");
 for (row,label) in [(9,b"INSTALL FIRMWARE" as &[u8]),(10,b"DOWNLOAD AVAILABLE UPDATE"),(11,b"ADD FAVOURITE"),(12,b"SOURCE / INFO")] {detail.button(row,if row==9{ui::MINT}else{ui::TEXT},label);}
 detail.set(14,ui::CYAN,b"REC: BACK");let image=snapshot(&mut detail,"detail");
 assert_eq!(image[64*240+8],ui::BG);assert_eq!(image[145*240+8],ui::CYAN);
 // Description is plain text, never a panel. Action text stays inside its right padding.
 for y in 64..128 {assert_eq!(image[y*240+8],ui::BG);}
 for y in 144..208 {for x in 232..240{assert_eq!(image[y*240+x],ui::BG);}}
 let mut search=ui::Screen::new();search.clear(b"SEARCH FIRMWARE");search.set(2,ui::TEXT,b"LOOM");
 search.set(5,ui::DIM,b"PLAY THE KEY UNDER EACH LETTER");search.set(6,ui::DIM,b"OCT- CAPITALS / OCT+ NUMBERS");
 let labels=core::array::from_fn(|i|if i<26{b'a'+i as u8}else{b'<'});search.keyboard(&labels,1);
 search.set(13,ui::DIM,b"F3 FIRST KEY / G5 < DELETE");search.set(14,ui::CYAN,b"PLAY: SEARCH / REC: CANCEL");
 let image=snapshot(&mut search,"search");assert_eq!(image[190*240+10],ui::CYAN);
 search.keyboard(&labels,0);let mut lines=0;search.draw(|_,_|lines+=1);assert_eq!(lines,80);
 let mut gallery=ui::Screen::new();gallery.clear(b"BROWSE");gallery.cards();gallery.set(3,ui::MINT,b"SLOOP");
 let image=snapshot(&mut gallery,"title-check");
 let text_rows:Vec<_>=(48..80).filter(|y|(46..222).any(|x|image[y*240+x]==ui::TEXT)).collect();
 assert_eq!(text_rows.first(),Some(&54));assert_eq!(text_rows.last(),Some(&67));assert_eq!(text_rows.len(),14);
 let mut bottom=ui::Screen::new();bottom.clear(b"SAVED FIRMWARE");bottom.button(13,ui::MINT,b"DELETE FROM SD");bottom.set(14,ui::CYAN,b"REC: BACK");
 let image=snapshot(&mut bottom,"delete-action");assert_eq!(image[209*240+8],ui::CYAN);assert_eq!(image.len(),240*240);
 let mut dec=encoders::Decoder::NEW;dec.sample(false,false,0);for (i,(a,b))in [(false,true),(true,true),(true,false),(false,false)].into_iter().enumerate(){dec.sample(a,b,i as u32+1);}let first=dec.take();assert!(first.abs()==1);assert_eq!(dec.take(),0);
 for(i,(a,b))in [(true,false),(true,true),(false,true),(false,false)].into_iter().enumerate(){dec.sample(a,b,i as u32+10);}assert_eq!(dec.take(),-first);
 println!("UI raster bounds and encoder direction/detents OK");
}
