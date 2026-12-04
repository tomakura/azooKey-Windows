// reference to the original code:
// https://github.com/google/mozc/blob/master/src/win32/tip/tip_surrounding_text.cc

use std::{mem::ManuallyDrop, rc::Rc};

use anyhow::Result;
use windows::{
    core::{IUnknown, Interface},
    Win32::UI::TextServices::{
        ITfCompartmentMgr, ITfContext, ITfDocumentMgr, GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT,
        TF_ANCHOR_END, TF_ANCHOR_START, TF_DEFAULT_SELECTION, TF_HALTCOND, TF_HF_OBJECT,
        TF_SELECTION, TF_TF_MOVESTART, TS_SS_TRANSITORY,
    },
};

use crate::engine::state::IMEState;

use super::{edit_session::edit_session, factory::TextServiceFactory};

impl TextServiceFactory {
    fn to_parent_document_if_exists(
        &self,
        document_manager: Option<ITfDocumentMgr>,
    ) -> Result<ITfDocumentMgr> {
        let document_manager = match document_manager {
            Some(doc_mgr) => doc_mgr,
            None => return Err(anyhow::anyhow!("Document manager is null")),
        };

        unsafe {
            // Get top context
            let context = match document_manager.GetTop() {
                Ok(ctx) => ctx,
                Err(_) => return Ok(document_manager),
            };

            // Get status
            let status = match context.GetStatus() {
                Ok(s) => s,
                Err(_) => return Ok(document_manager),
            };

            // Check if context is transitory
            if (status.dwStaticFlags & TS_SS_TRANSITORY) != TS_SS_TRANSITORY {
                return Ok(document_manager);
            }

            // Get compartment manager
            let compartment_mgr = match document_manager.cast::<ITfCompartmentMgr>() {
                Ok(mgr) => mgr,
                Err(_) => return Ok(document_manager),
            };

            // Get compartment
            let compartment = match compartment_mgr
                .GetCompartment(&GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT)
            {
                Ok(comp) => comp,
                Err(_) => return Ok(document_manager),
            };

            // Get value
            let variant = match compartment.GetValue() {
                Ok(var) => var,
                Err(_) => return Ok(document_manager),
            };

            // Use a cloned IUnknown from VARIANT to avoid invalid reference-count handling.
            // If this is not VT_UNKNOWN (or null), treat it as "parent not available".
            let variant_unk = match IUnknown::try_from(&variant) {
                Ok(unk) => unk,
                Err(_) => return Ok(document_manager),
            };

            match variant_unk.cast::<ITfDocumentMgr>() {
                Ok(parent_doc_mgr) => Ok(parent_doc_mgr),
                Err(_) => Ok(document_manager),
            }
        }
    }

    fn to_parent_context_if_exists(&self, context: Option<ITfContext>) -> Result<ITfContext> {
        let context = match context {
            Some(ctx) => ctx,
            None => return Err(anyhow::anyhow!("Context is null")),
        };

        unsafe {
            // Get document manager
            let document_mgr = match context.GetDocumentMgr() {
                Ok(doc_mgr) => doc_mgr,
                Err(_) => return Ok(context),
            };

            // Get parent document
            let parent_doc_mgr = self.to_parent_document_if_exists(Some(document_mgr))?;

            // Get top context from parent document
            let parent_context = match parent_doc_mgr.GetTop() {
                Ok(ctx) => ctx,
                Err(_) => return Ok(context),
            };

            Ok(parent_context)
        }
    }

    pub fn update_context(&self, preview: &str, suffix: &str) -> Result<()> {
        let result: Result<()> = (|| unsafe {
            let text_service = self.borrow()?;

            let context = text_service.context::<ITfContext>()?;
            let parent_context = self.to_parent_context_if_exists(Some(context))?;

            let surrounding_text = edit_session::<(String, String)>(
                text_service.tid,
                parent_context.clone(),
                Rc::new({
                    let composition_count =
                        preview.encode_utf16().count() + suffix.encode_utf16().count();
                    let composition_count = i32::try_from(composition_count)?;

                    move |cookie| {
                        // 2. Get the selection from the parent context.
                        let mut pselection: [TF_SELECTION; 1] = [TF_SELECTION::default()];
                        let mut pfetched = 0;
                        parent_context.GetSelection(
                            cookie,
                            TF_DEFAULT_SELECTION,
                            &mut pselection,
                            &mut pfetched,
                        )?;

                        if pfetched == 0 {
                            return Ok(Default::default());
                        }

                        let range = match pselection[0].range.as_ref() {
                            Some(range) => range.Clone()?,
                            None => return Ok(Default::default()),
                        };

                        let mut preceding_range_shifted = 0;

                        let halt_cond = TF_HALTCOND {
                            pHaltRange: ManuallyDrop::new(None),
                            aHaltPos: TF_ANCHOR_START,
                            dwFlags: TF_HF_OBJECT,
                        };

                        let preceding_range = range.Clone()?;
                        preceding_range.Collapse(cookie, TF_ANCHOR_START)?;
                        preceding_range.ShiftStart(
                            cookie,
                            -composition_count,
                            &mut preceding_range_shifted,
                            &halt_cond,
                        )?;

                        // Anchor the context window before the entire composition, even
                        // when the current input is longer than the context window.
                        preceding_range.Collapse(cookie, TF_ANCHOR_START)?;
                        preceding_range.ShiftStart(
                            cookie,
                            -(CONTEXT_UNITS as i32),
                            &mut preceding_range_shifted,
                            &halt_cond,
                        )?;

                        let mut pchtext = [0u16; CONTEXT_UNITS];
                        let mut pcch = 0;
                        preceding_range.GetText(
                            cookie,
                            TF_TF_MOVESTART,
                            &mut pchtext,
                            &mut pcch,
                        )?;

                        let preceding = preceding_text(&pchtext[..pcch as usize])?;

                        // The selection sits at the end of the composition, so the text after it
                        // is what the reading continues into. Failing to read it keeps the
                        // preceding text.
                        let following = (|| -> Result<String> {
                            let following_range = range.Clone()?;
                            following_range.Collapse(cookie, TF_ANCHOR_END)?;
                            let mut following_range_shifted = 0;
                            following_range.ShiftEnd(
                                cookie,
                                RIGHT_CONTEXT_UNITS as i32,
                                &mut following_range_shifted,
                                &halt_cond,
                            )?;
                            let mut pchtext = [0u16; RIGHT_CONTEXT_UNITS];
                            let mut pcch = 0;
                            following_range.GetText(
                                cookie,
                                TF_TF_MOVESTART,
                                &mut pchtext,
                                &mut pcch,
                            )?;
                            following_text(&pchtext[..pcch as usize])
                        })()
                        .unwrap_or_else(|error| {
                            tracing::warn!("Failed to read text after the composition: {error:?}");
                            String::new()
                        });

                        Ok((preceding, following))
                    }
                }),
            )?;

            let Some((preceding_text, following_text)) = surrounding_text else {
                return Ok(());
            };

            let Some(mut ipc_service) = IMEState::get()?.ipc_service.clone() else {
                return Ok(());
            };

            ipc_service.set_context(preceding_text, following_text)?;

            Ok(())
        })();

        if let Err(error) = result {
            tracing::warn!("Failed to update surrounded text context: {error:?}");
        }

        Ok(())
    }
}

/// Zenzai reads up to 128 characters of left context; a clue farther back than the
/// converter's default 40 characters still disambiguates homophones.
const CONTEXT_UNITS: usize = 128;

/// zenz-v3.2 reads up to 40 characters after the cursor; the engine trims to that.
const RIGHT_CONTEXT_UNITS: usize = 64;

fn following_text(units: &[u16]) -> Result<String> {
    // A bounded UTF-16 range may end in the middle of a surrogate pair.
    let units = if units
        .last()
        .is_some_and(|unit| (0xD800..=0xDBFF).contains(unit))
    {
        &units[..units.len() - 1]
    } else {
        units
    };
    Ok(String::from_utf16(units)?)
}

fn preceding_text(units: &[u16]) -> Result<String> {
    // A bounded UTF-16 range may start in the middle of a surrogate pair.
    let units = if units
        .first()
        .is_some_and(|unit| (0xDC00..=0xDFFF).contains(unit))
    {
        &units[1..]
    } else {
        units
    };
    Ok(String::from_utf16(units)?)
}

#[cfg(test)]
mod tests {
    use super::{following_text, preceding_text};

    #[test]
    fn bounded_context_keeps_complete_unicode_characters() {
        let text = "😀この仕様を確認した。𠮷田さんからの依頼です。";
        let units: Vec<_> = text.encode_utf16().collect();
        assert_eq!(preceding_text(&units).unwrap(), text);
        assert_eq!(
            preceding_text(&units[1..]).unwrap(),
            "この仕様を確認した。𠮷田さんからの依頼です。"
        );
        assert!(preceding_text(&[0xD800]).is_err());
        assert_eq!(following_text(&units).unwrap(), text);
        assert_eq!(
            following_text(&units[..units.len() - 1]).unwrap(),
            "😀この仕様を確認した。𠮷田さんからの依頼です"
        );
        let cut = text.encode_utf16().position(|unit| unit == 0xDFB7).unwrap();
        assert_eq!(
            following_text(&units[..cut]).unwrap(),
            "😀この仕様を確認した。"
        );
        assert!(following_text(&[0xDC00]).is_err());
    }
}
