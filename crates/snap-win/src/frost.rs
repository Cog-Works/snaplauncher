//! Frosted glass: a wide blur, a little more vivid, over what Windows shows
//! behind a window. Its own backdrop alone leaves shapes and text discernible.
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, CompositionEffectSourceParameter, Compositor,
};
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result, h, implement, w};
use windows_collections::IIterable;

// d2d1effects.h: CLSID_D2D1GaussianBlur and CLSID_D2D1Saturation.
const GAUSSIAN_BLUR: GUID = GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);
const SATURATION: GUID = GUID::from_u128(0x5cb2d9cf_327d_459f_a0ce_40c0b2086bf7);
const BALANCED: u32 = 1;
/// Repeats the edge pixels: a soft border would darken the panes' rims.
const HARD_BORDER: u32 = 1;
/// Blurring averages colours toward grey. This puts some of them back.
const VIVIDNESS: f32 = 1.25;

#[derive(Clone, Copy)]
enum Value {
    Float(f32),
    Enum(u32),
}

/// One Direct2D effect, described to the compositor.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    name: HSTRING,
    values: Vec<Value>,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffectSource_Impl for Effect_Impl {}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.clone())
    }

    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // SAFETY: the compositor passes a terminated name and two out-pointers.
        unsafe {
            if name.as_wide() != w!("Amount").as_wide() {
                return Err(E_INVALIDARG.into());
            }
            index.write(0);
            mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT);
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.values.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match self.values.get(index as usize) {
            Some(Value::Float(value)) => PropertyValue::CreateSingle(*value)?.cast(),
            Some(Value::Enum(value)) => PropertyValue::CreateUInt32(*value)?.cast(),
            None => Err(E_BOUNDS.into()),
        }
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        match index {
            0 => Ok(self.source.clone()),
            _ => Err(E_BOUNDS.into()),
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

/// `behind` frosted. `set_blur` changes how much without another brush.
pub fn brush(compositor: &Compositor, behind: &CompositionBrush) -> Result<CompositionEffectBrush> {
    let blur: IGraphicsEffect = Effect {
        id: GAUSSIAN_BLUR,
        name: h!("Blur").clone(),
        values: vec![
            Value::Float(0.),
            Value::Enum(BALANCED),
            Value::Enum(HARD_BORDER),
        ],
        source: CompositionEffectSourceParameter::Create(h!("Behind"))?.cast()?,
    }
    .into();
    let vivid: IGraphicsEffect = Effect {
        id: SATURATION,
        name: h!("Vivid").clone(),
        values: vec![Value::Float(VIVIDNESS)],
        source: blur.cast()?,
    }
    .into();
    let changing = IIterable::<HSTRING>::from(vec![h!("Blur.Amount").clone()]);
    let brush = compositor
        .CreateEffectFactoryWithProperties(&vivid, &changing)?
        .CreateBrush()?;
    brush.SetSourceParameter(h!("Behind"), behind)?;
    Ok(brush)
}

/// The blur's standard deviation, in physical pixels.
pub fn set_blur(brush: &CompositionEffectBrush, sigma: f32) -> Result<()> {
    brush.Properties()?.InsertScalar(h!("Blur.Amount"), sigma)
}
