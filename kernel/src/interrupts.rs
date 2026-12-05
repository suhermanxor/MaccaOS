use crate::{console, gdt, input, mouse, timer};
use pc_keyboard::{layouts, DecodedKey, HandleControl, KeyCode, Keyboard, ScancodeSet1};
use pic8259::ChainedPics;
use spin::{Lazy, Mutex, Once};
use x86_64::instructions::port::Port;
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

pub const PIC_1_OFFSET: u8 = 32;
pub const PIC_2_OFFSET: u8 = PIC_1_OFFSET + 8;

pub static PICS: Mutex<ChainedPics> =
    Mutex::new(unsafe { ChainedPics::new(PIC_1_OFFSET, PIC_2_OFFSET) });

// MapLettersToUnicode: Ctrl+S -> '\u{13}', Ctrl+Q -> '\u{11}' (dipakai editor)
static KEYBOARD: Lazy<Mutex<Keyboard<layouts::Us104Key, ScancodeSet1>>> = Lazy::new(|| {
    Mutex::new(Keyboard::new(
        ScancodeSet1::new(),
        layouts::Us104Key,
        HandleControl::MapLettersToUnicode,
    ))
});

static IDT: Once<InterruptDescriptorTable> = Once::new();

pub fn init() {
    let idt = IDT.call_once(|| {
        let mut idt = InterruptDescriptorTable::new();
        idt.divide_error.set_handler_fn(divide_error);
        idt.breakpoint.set_handler_fn(breakpoint);
        idt.invalid_opcode.set_handler_fn(invalid_opcode);
        idt.general_protection_fault.set_handler_fn(general_protection);
        idt.page_fault.set_handler_fn(page_fault);
        unsafe {
            idt.double_fault
                .set_handler_fn(double_fault)
                .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
        }
        idt[PIC_1_OFFSET].set_handler_fn(timer_handler);
        idt[PIC_1_OFFSET + 1].set_handler_fn(keyboard_handler);
        idt[PIC_2_OFFSET + 4].set_handler_fn(mouse_handler); // IRQ12
        idt
    });
    idt.load();
}

/// Remap PIC (supaya IRQ tidak bentrok dengan exception CPU).
/// Dibuka: IRQ0 (timer), IRQ1 (keyboard), IRQ2 (cascade ke PIC kedua), IRQ12 (mouse).
pub fn init_pics() {
    let mut pics = PICS.lock();
    unsafe {
        pics.initialize();
        pics.write_masks(0b1111_1000, 0b1110_1111);
    }
}

pub fn hlt_loop() -> ! {
    loop {
        x86_64::instructions::hlt();
    }
}

fn fatal(name: &str, frame: &InterruptStackFrame) {
    unsafe { console::force_unlock() };
    console::set_color(console::RED);
    println!("\n*** EXCEPTION: {} ***", name);
    println!("{:#?}", frame);
}

extern "x86-interrupt" fn breakpoint(frame: InterruptStackFrame) {
    console::set_color(console::MINT);
    println!("[exception] BREAKPOINT di {:?}", frame.instruction_pointer);
    console::reset_color();
}

extern "x86-interrupt" fn divide_error(frame: InterruptStackFrame) {
    fatal("DIVIDE ERROR", &frame);
    hlt_loop();
}

extern "x86-interrupt" fn invalid_opcode(frame: InterruptStackFrame) {
    fatal("INVALID OPCODE", &frame);
    hlt_loop();
}

extern "x86-interrupt" fn general_protection(frame: InterruptStackFrame, code: u64) {
    fatal("GENERAL PROTECTION FAULT", &frame);
    println!("Error code: {:#x}", code);
    hlt_loop();
}

extern "x86-interrupt" fn page_fault(frame: InterruptStackFrame, code: PageFaultErrorCode) {
    fatal("PAGE FAULT", &frame);
    println!("Alamat diakses: {:#x}", Cr2::read_raw());
    println!("Error code: {:?}", code);
    hlt_loop();
}

extern "x86-interrupt" fn double_fault(frame: InterruptStackFrame, _code: u64) -> ! {
    fatal("DOUBLE FAULT", &frame);
    hlt_loop();
}

extern "x86-interrupt" fn timer_handler(_frame: InterruptStackFrame) {
    timer::tick();
    unsafe { PICS.lock().notify_end_of_interrupt(PIC_1_OFFSET) };
}

extern "x86-interrupt" fn keyboard_handler(_frame: InterruptStackFrame) {
    let scancode: u8 = unsafe { Port::new(0x60).read() };
    {
        let mut kb = KEYBOARD.lock();
        if let Ok(Some(event)) = kb.add_byte(scancode) {
            match kb.process_keyevent(event) {
                Some(DecodedKey::Unicode(c)) => input::push(c),
                Some(DecodedKey::RawKey(KeyCode::ArrowUp)) => input::push(input::UP),
                Some(DecodedKey::RawKey(KeyCode::ArrowDown)) => input::push(input::DOWN),
                Some(DecodedKey::RawKey(KeyCode::ArrowLeft)) => input::push(input::LEFT),
                Some(DecodedKey::RawKey(KeyCode::ArrowRight)) => input::push(input::RIGHT),
                Some(DecodedKey::RawKey(KeyCode::Home)) => input::push(input::HOME),
                Some(DecodedKey::RawKey(KeyCode::End)) => input::push(input::END),
                Some(DecodedKey::RawKey(KeyCode::PageUp)) => input::push(input::PGUP),
                Some(DecodedKey::RawKey(KeyCode::PageDown)) => input::push(input::PGDN),
                _ => {}
            }
        }
    }
    unsafe { PICS.lock().notify_end_of_interrupt(PIC_1_OFFSET + 1) };
}

extern "x86-interrupt" fn mouse_handler(_frame: InterruptStackFrame) {
    let b: u8 = unsafe { Port::new(0x60).read() };
    mouse::handle_byte(b);
    unsafe { PICS.lock().notify_end_of_interrupt(PIC_2_OFFSET + 4) };
}
