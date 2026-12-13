
use crate::Error;
use core::mem::MaybeUninit;

pub use crate::util::{inner_u32, inner_u64};

unsafe extern "C" {
    fn csrngInitialize() -> u32;
    fn csrngExit();
    fn csrngGetRandomBytes(
        out: *mut u8, size: usize
    ) -> u32;
}

pub fn fill_inner(
    dest: &mut [MaybeUninit<u8>]
) -> Result<(), Error> {
    if dest.is_empty() {
        return Ok(());
    }

    unsafe {
        if csrngInitialize() != 0 {
            return Err(Error::new_custom(1));
        }

        let mut result = Ok(());

        for chunk in dest.chunks_mut(256) {
            if csrngGetRandomBytes(
                chunk.as_mut_ptr().cast(),
                chunk.len()
            ) != 0 {
                result = Err(Error::new_custom(2));
                break;
            }
        }

        csrngExit();
        result
    }
}
