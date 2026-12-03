//! Bounded retirement on the context thread. Decoder images outlive all GPU reads.
use super::*;
use std::cell::{Cell,RefCell};
struct Item{texture:u32,image:Handle,display:Handle,sync:Handle,_buffer:Image}
pub(super) struct Retirement{pub enabled:Cell<bool>,queue:RefCell<VecDeque<Item>>}
impl Retirement{
 pub fn new()->Self{Self{enabled:Cell::new(crate::frame_quality::experiment()),queue:RefCell::new(VecDeque::new())}}
 fn release(item:Item){unsafe{if !item.sync.is_null(){glDeleteSync(item.sync);}glDeleteTextures(1,&item.texture);eglDestroyImageKHR(item.display,item.image);}drop(item);}
 pub fn collect(&self,blocking:bool){let mut q=self.queue.borrow_mut();
  while let Some(item)=q.front(){let status=unsafe{glClientWaitSync(item.sync,if blocking{1}else{0},if blocking{1_000_000}else{0})};
   if status==0x911A||status==0x911C{Self::release(q.pop_front().unwrap());}
   else if status==0x911D{unsafe{glFinish()};self.enabled.set(false);while let Some(i)=q.pop_front(){Self::release(i);}crate::frame_quality::note("Fence failure: synchronous retirement restored".into());break;}
   else{break;}
  }
 }
 pub fn retire(&self,texture:u32,image:Handle,display:Handle,buffer:Image){
  self.collect(false);
  // Two retired images plus four live reader images fit in experimental maxImages=8.
  if self.queue.borrow().len()>=2{self.collect(true);if self.queue.borrow().len()>=2{unsafe{glFinish()};self.collect(false);}}
  if !self.enabled.get(){unsafe{glFinish()};Self::release(Item{texture,image,display,sync:ptr::null_mut(),_buffer:buffer});return;}
  let sync=unsafe{let s=glFenceSync(0x9117,0);glFlush();s};
  if sync.is_null(){unsafe{glFinish()};self.enabled.set(false);Self::release(Item{texture,image,display,sync,_buffer:buffer});}
  else{self.queue.borrow_mut().push_back(Item{texture,image,display,sync,_buffer:buffer});}
 }
}
impl Drop for Retirement{fn drop(&mut self){unsafe{glFinish()};for item in self.queue.get_mut().drain(..){Self::release(item);}}}
